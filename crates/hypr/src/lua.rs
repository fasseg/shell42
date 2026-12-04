/// Quotes `s` as a Lua string literal. Every user- or system-supplied string that ends up in an
/// `eval`/`dispatch` must go through here.
pub fn lua_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\{:03}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::lua_str;

    #[test]
    fn escapes() {
        assert_eq!(lua_str("abc"), r#""abc""#);
        assert_eq!(lua_str(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(lua_str("x\ny"), r#""x\ny""#);
        assert_eq!(lua_str("\x01"), r#""\001""#);
        assert_eq!(lua_str("]]--"), r#""]]--""#);
    }
}
