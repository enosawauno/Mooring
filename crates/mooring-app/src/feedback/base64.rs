//! 极小的 base64 解码，只服务「粘贴进来的一张图」。
//!
//! 不为这一处调用引一个 crate：输入永远是浏览器 `FileReader.readAsDataURL` 产出的
//! 标准 padded base64，不需要流式、URL-safe 与编码方向。解码失败一律报错，
//! 不做「能解多少算多少」——写进草稿的半个文件比直接拒绝更难查。
//!
//! 这个文件不认识 PNG、不认识附件上限，只负责把字符变回字节。

/// 解出字节；任何非法字符、错位的填充、不是 4 的倍数都算错。
pub fn decode(text: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    let mut symbols = 0usize;
    let mut padding = 0usize;

    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            // 填充只允许出现在末尾，见到就先记账，后面再有数据字符即报错。
            b'=' => {
                padding += 1;
                continue;
            }
            // 换行只是排版，不改变内容。
            b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return Err("附件内容不是有效的 base64".to_string()),
        };
        if padding > 0 {
            return Err("附件内容的填充符位置不对".to_string());
        }
        symbols += 1;
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((acc >> bits) & 0xff) as u8);
            acc &= (1u32 << bits) - 1;
        }
    }

    if padding > 2 {
        return Err("附件内容的填充符位置不对".to_string());
    }
    // 只有「字符数 + 填充数」是 4 的倍数才是完整的编码；截断输入按错处理。
    if !text.is_empty() && (symbols + padding) % 4 != 0 {
        return Err("附件内容的长度不对".to_string());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn padded_groups_decode_to_their_bytes() {
        assert_eq!(decode("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode("aGk=").unwrap(), b"hi");
        assert_eq!(decode("TWFu").unwrap(), b"Man");
    }

    #[test]
    fn line_breaks_are_not_content() {
        assert_eq!(decode("aGVs\nbG8=").unwrap(), b"hello");
    }

    #[test]
    fn a_truncated_group_is_rejected() {
        assert!(decode("aGVsbG8").is_err());
    }

    #[test]
    fn characters_after_padding_are_rejected() {
        assert!(decode("aGk=aGk=").is_err());
    }

    #[test]
    fn an_unknown_symbol_is_rejected() {
        assert!(decode("aGVs*bG8=").is_err());
    }
}
