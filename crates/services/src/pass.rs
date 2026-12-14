//! password-store: entry listing and typing/copying a password. The secret only travels through
//! pipes (never argv or logs) and is held in zeroized buffers.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;
use zeroize::Zeroizing;

/// wl-copy exits once it has read stdin and forked its server.
const COPY_TIMEOUT: Duration = Duration::from_secs(10);

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().filter(|v| !v.is_empty())
}

/// Expands a leading `~` and `$VAR` / `${VAR}` (unset → empty) using `get`.
fn expand(s: &str, get: impl Fn(&str) -> Option<String>) -> String {
    let home = || get("HOME").unwrap_or_default();
    let s = match s.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", home()),
        _ => s.to_owned(),
    };
    let name_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(braced) = after.strip_prefix('{')
            && let Some(end) = braced.find('}')
        {
            out.push_str(&get(&braced[..end]).unwrap_or_default());
            rest = &braced[end + 1..];
            continue;
        }
        let len = after.find(|c| !name_char(c)).unwrap_or(after.len());
        if len == 0 {
            out.push('$');
        } else {
            out.push_str(&get(&after[..len]).unwrap_or_default());
        }
        rest = &after[len..];
    }
    out.push_str(rest);
    out
}

fn store_dir_with(cfg_store: &str, get: impl Fn(&str) -> Option<String>) -> PathBuf {
    let dir = expand(cfg_store.trim(), &get);
    if !dir.is_empty() {
        return dir.into();
    }
    get("PASSWORD_STORE_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(get("HOME").unwrap_or_default()).join(".password-store"))
}

/// Configured store (with `~`/env expansion), else `$PASSWORD_STORE_DIR`, else `~/.password-store`.
pub fn store_dir(cfg_store: &str) -> PathBuf {
    store_dir_with(cfg_store, env)
}

/// All `*.gpg` entries below `dir` (relative, without extension), naturally sorted. Skips
/// dot-dirs and symlinked dirs.
pub fn entries(dir: &Path) -> Vec<String> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let path = e.path();
            let name = e.file_name();
            let hidden = name.to_str().is_none_or(|n| n.starts_with('.'));
            if ft.is_dir() {
                if !hidden {
                    walk(root, &path, out);
                }
                continue;
            }
            // Symlinks: only to files.
            if ft.is_symlink() && !path.metadata().is_ok_and(|m| m.is_file()) {
                continue;
            }
            let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) else { continue };
            if let Some(entry) = rel.strip_suffix(".gpg")
                && !entry.is_empty()
                && !entry.ends_with('/')
            {
                out.push(entry.to_owned());
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort_by(|a, b| crate::sys::natural_cmp(&a.to_lowercase(), &b.to_lowercase()));
    out
}

/// Safe to hand to `pass`: non-empty, no leading `-`, no `..` component, no NUL/CR/LF.
pub fn valid_entry(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && !name.split('/').any(|c| c == "..")
        && !name.contains(['\0', '\n', '\r'])
}

/// `pass show`'s first line (without line ending).
async fn first_line(entry: &str, store: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    if !valid_entry(entry) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pass entry"));
    }
    // A directory would make `pass show` print a tree instead.
    if !store.join(format!("{entry}.gpg")).is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("no pass entry {entry}")));
    }
    let out = Command::new("pass")
        .args(["show", "--", entry])
        .env("PASSWORD_STORE_DIR", store)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await?;
    let stdout = Zeroizing::new(out.stdout);
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(io::Error::other(format!("pass show failed ({}): {}", out.status, err.trim())));
    }
    let mut line = stdout.split(|b| *b == b'\n').next().unwrap_or_default();
    if let Some(l) = line.strip_suffix(b"\r") {
        line = l;
    }
    if line.is_empty() {
        return Err(io::Error::other("pass entry has an empty first line"));
    }
    Ok(Zeroizing::new(line.to_vec()))
}

/// Spawns `cmd`, writes `data` to its stdin, closes it and waits for exit.
async fn feed(cmd: &mut Command, data: &[u8]) -> io::Result<()> {
    let prog = cmd.as_std().get_program().to_string_lossy().into_owned();
    // No output pipes: wl-copy's forked server would keep them open.
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
    let mut stdin = child.stdin.take().ok_or_else(|| io::Error::other("no stdin"))?;
    stdin.write_all(data).await?;
    stdin.shutdown().await?;
    drop(stdin);
    let st = tokio::time::timeout(COPY_TIMEOUT, child.wait())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, format!("{prog} timed out")))??;
    if st.success() { Ok(()) } else { Err(io::Error::other(format!("{prog} failed ({st})"))) }
}

/// `wtype` argv: 10 ms per key, text from stdin. No `-s`: wtype rejects 0 ("Invalid sleep
/// time") and we wait before spawning it anyway.
const WTYPE_ARGS: [&str; 3] = ["-d", "10", "-"];

/// Types the entry's first line with `wtype` after `delay` (time for the target to get focus).
/// wtype's stderr stays closed: its messages can name keysyms of the secret.
pub async fn type_first_line(entry: &str, store: &Path, delay: Duration) -> io::Result<()> {
    let line = first_line(entry, store).await?;
    tokio::time::sleep(delay).await;
    feed(Command::new("wtype").args(WTYPE_ARGS), &line).await
}

/// Copies the entry's first line to the clipboard, marked sensitive.
pub async fn copy_first_line(entry: &str, store: &Path) -> io::Result<()> {
    let line = first_line(entry, store).await?;
    feed(Command::new("wl-copy").arg("--sensitive"), &line).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn get(k: &str) -> Option<String> {
        match k {
            "HOME" => Some("/home/u".into()),
            "XDG_DATA_HOME" => Some("/data".into()),
            "PASSWORD_STORE_DIR" => Some("/env/store".into()),
            _ => None,
        }
    }

    #[test]
    fn expands() {
        assert_eq!(expand("~", get), "/home/u");
        assert_eq!(expand("~/pw", get), "/home/u/pw");
        assert_eq!(expand("~x/pw", get), "~x/pw");
        assert_eq!(expand("$XDG_DATA_HOME/pass", get), "/data/pass");
        assert_eq!(expand("${XDG_DATA_HOME}x/$HOME", get), "/datax//home/u");
        assert_eq!(expand("$UNSET/a", get), "/a");
        assert_eq!(expand("a$/b$", get), "a$/b$");
        assert_eq!(expand("${UNCLOSED", get), "${UNCLOSED");
    }

    #[test]
    fn store_dir_fallbacks() {
        assert_eq!(store_dir_with("~/s", get), PathBuf::from("/home/u/s"));
        assert_eq!(store_dir_with("", get), PathBuf::from("/env/store"));
        assert_eq!(store_dir_with("$UNSET", get), PathBuf::from("/env/store"));
        let no_env = |k: &str| (k == "HOME").then(|| "/home/u".to_owned());
        assert_eq!(store_dir_with("", no_env), PathBuf::from("/home/u/.password-store"));
    }

    #[test]
    fn wtype_times_nonzero() {
        // wtype exits with "Invalid sleep time" on a 0 ms `-s`/`-d`, before typing anything.
        for w in WTYPE_ARGS.windows(2).filter(|w| matches!(w[0], "-s" | "-d")) {
            assert_ne!(w[1].parse::<u32>().unwrap(), 0, "{w:?}");
        }
    }

    #[test]
    fn validates() {
        for ok in ["a", "web/site.com", "a b/c", "x..y", ".hidden"] {
            assert!(valid_entry(ok), "{ok}");
        }
        for bad in ["", "-a", "--", "../x", "a/../b", "a/..", "..", "a\nb", "a\0b", "a\rb"] {
            assert!(!valid_entry(bad), "{bad:?}");
        }
    }

    #[test]
    fn walks_store() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        for f in ["b.gpg", "A.gpg", "x10.gpg", "x9.gpg", "sub/deep/c.gpg", ".git/objects/z.gpg", ".gpg-id", "note.txt", ".gpg"] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "").unwrap();
        }
        std::os::unix::fs::symlink(root, root.join("loop")).unwrap();
        std::os::unix::fs::symlink(root.join("b.gpg"), root.join("link.gpg")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), root.join("dangling.gpg")).unwrap();
        assert_eq!(entries(root), ["A", "b", "link", "sub/deep/c", "x9", "x10"]);
        assert!(entries(&root.join("missing")).is_empty());
    }

    #[tokio::test]
    async fn rejects_before_running_pass() {
        let d = tempfile::tempdir().unwrap();
        let e = type_first_line("../etc/passwd", d.path(), Duration::ZERO).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        std::fs::create_dir(d.path().join("dir")).unwrap();
        let e = copy_first_line("dir", d.path()).await.unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }
}
