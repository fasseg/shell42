//! Clipboard history through `cliphist` (argv only, no shell).

use std::io;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

const PREVIEW_MAX: usize = 200;
/// wl-copy exits once it has read stdin and forked its server.
const COPY_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Raw `cliphist list` line (`id\tpreview`), fed back to decode/delete.
    pub line: String,
    pub id: u64,
    /// Single-line, at most 200 chars.
    pub preview: String,
    /// Preview starts with `[[ binary data`.
    pub binary: bool,
}

/// Parses `cliphist list` output; malformed lines are skipped.
pub fn parse(list_output: &str, max: usize) -> Vec<Entry> {
    list_output
        .lines()
        .filter_map(|line| {
            let (id, raw) = line.split_once('\t')?;
            let id = id.parse().ok()?;
            let preview: String =
                raw.chars().take(PREVIEW_MAX).map(|c| if c.is_control() { ' ' } else { c }).collect();
            Some(Entry { line: line.to_owned(), id, binary: preview.starts_with("[[ binary data"), preview })
        })
        .take(max)
        .collect()
}

fn fail(what: &str, st: ExitStatus, stderr: &[u8]) -> io::Error {
    let msg = String::from_utf8_lossy(stderr);
    let msg = msg.trim();
    if msg.is_empty() { io::Error::other(format!("{what}: {st}")) } else { io::Error::other(format!("{what}: {st}: {msg}")) }
}

fn cliphist(args: &[&str]) -> Command {
    let mut c = Command::new("cliphist");
    c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c
}

/// Runs cliphist with `input` (plus newline) on stdin; returns stdout.
async fn run(args: &[&str], input: Option<&str>) -> io::Result<Vec<u8>> {
    let mut cmd = cliphist(args);
    if input.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn()?;
    if let (Some(input), Some(mut stdin)) = (input, child.stdin.take()) {
        stdin.write_all(format!("{input}\n").as_bytes()).await?;
    }
    let out = child.wait_with_output().await?;
    if !out.status.success() {
        return Err(fail(&format!("cliphist {}", args.join(" ")), out.status, &out.stderr));
    }
    Ok(out.stdout)
}

pub async fn list(max: usize) -> io::Result<Vec<Entry>> {
    let out = run(&["list"], None).await?;
    Ok(parse(&String::from_utf8_lossy(&out), max))
}

/// Decodes `line` and hands the content to `wl-copy`.
pub async fn copy(line: &str) -> io::Result<()> {
    let mut decode = cliphist(&["decode"]).stdin(Stdio::piped()).spawn()?;
    let content: Stdio = decode.stdout.take().ok_or_else(|| io::Error::other("no decode stdout"))?.try_into()?;
    // wl-copy's forked server keeps inherited fds open: don't pipe its output.
    let mut wl = Command::new("wl-copy")
        .stdin(content)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    if let Some(mut stdin) = decode.stdin.take() {
        stdin.write_all(format!("{line}\n").as_bytes()).await?;
    }
    let (dec, wl) = tokio::time::timeout(COPY_TIMEOUT, async { tokio::join!(decode.wait_with_output(), wl.wait()) })
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "clipboard copy timed out"))?;
    let dec = dec?;
    if !dec.status.success() {
        return Err(fail("cliphist decode", dec.status, &dec.stderr));
    }
    let wl = wl?;
    if !wl.success() {
        return Err(fail("wl-copy", wl, &[]));
    }
    Ok(())
}

pub async fn delete(line: &str) -> io::Result<()> {
    run(&["delete"], Some(line)).await.map(drop)
}

pub async fn wipe() -> io::Result<()> {
    run(&["wipe"], None).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_lines() {
        let out = "12\thello world\n\
                   bad line\n\
                   x\tnot a number\n\
                   11\t[[ binary data 2 KiB png 10x10 ]]\n\
                   10\ttab\there\x07bell\r\n\
                   9\t\n";
        let e = parse(out, 10);
        assert_eq!(e.len(), 4);
        assert_eq!(e[0], Entry { line: "12\thello world".into(), id: 12, preview: "hello world".into(), binary: false });
        assert!(e[1].binary);
        assert_eq!(e[1].id, 11);
        assert_eq!(e[2].preview, "tab here bell");
        assert_eq!(e[2].line, "10\ttab\there\x07bell");
        assert_eq!(e[3].preview, "");
    }

    #[test]
    fn respects_max() {
        assert_eq!(parse("1\ta\n2\tb\n3\tc\n", 2).iter().map(|e| e.id).collect::<Vec<_>>(), [1, 2]);
        assert!(parse("1\ta\n", 0).is_empty());
    }

    #[test]
    fn truncates_on_char_boundary() {
        let long = "ä".repeat(300);
        let e = parse(&format!("5\t{long}"), 1);
        assert_eq!(e[0].preview.chars().count(), 200);
        assert_eq!(e[0].line.len(), 2 + 600);
    }
}
