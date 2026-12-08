//! 够用的 JSON 解析。
//!
//! 只为一件事存在：读配置文件。所以支持的是规范里那六种值，不追求「一个库」该有的东西——
//! 不做序列化、不做数字保真、不做流式。
//!
//! 为什么不引 serde：这个仓库至今一个第三方 crate 都没有，配置文件又是「可手改、可进 Git」
//! 的东西，为它引一棵依赖树不划算。手写的代价是出错方式自己兜——所以这里的用例比代码长。

use std::fmt;

/// 解析出来的值。
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Value>),
    /// 保持键的原始顺序：报错时能指出「第几个字段」，而不是给一个哈希序。
    Obj(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Obj(fields) => fields
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    pub fn as_num(&self) -> Option<f64> {
        match self {
            Value::Num(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_arr(&self) -> Option<&[Value]> {
        match self {
            Value::Arr(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_obj(&self) -> Option<&[(String, Value)]> {
        match self {
            Value::Obj(fields) => Some(fields),
            _ => None,
        }
    }

    /// 给报错用的类型名。中文是为了让错误能直接贴进界面而不必再翻译一次。
    pub fn kind(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::Bool(_) => "布尔值",
            Value::Num(_) => "数字",
            Value::Str(_) => "字符串",
            Value::Arr(_) => "数组",
            Value::Obj(_) => "对象",
        }
    }
}

/// 解析错误。带字节偏移：手改的配置文件里，位置比描述管用。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    pub offset: usize,
    pub what: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "第 {} 字节：{}", self.offset, self.what)
    }
}

/// 解析一份完整的 JSON 文本。尾部还有东西就报错，不静默忽略。
pub fn parse(text: &str) -> Result<Value, Error> {
    let mut parser = Parser {
        bytes: text.as_bytes(),
        pos: 0,
    };
    parser.skip_space();
    let value = parser.value()?;
    parser.skip_space();
    if parser.pos != parser.bytes.len() {
        return Err(parser.error("值之后还有多余内容"));
    }
    Ok(value)
}

struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, what: impl Into<String>) -> Error {
        Error {
            offset: self.pos,
            what: what.into(),
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_space(&mut self) {
        while let Some(byte) = self.peek() {
            if matches!(byte, b' ' | b'\t' | b'\n' | b'\r') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn expect(&mut self, byte: u8) -> Result<(), Error> {
        if self.peek() == Some(byte) {
            self.pos += 1;
            Ok(())
        } else {
            Err(self.error(format!("这里应该是一个 `{}`", byte as char)))
        }
    }

    fn value(&mut self) -> Result<Value, Error> {
        match self.peek() {
            Some(b'{') => self.object(),
            Some(b'[') => self.array(),
            Some(b'"') => Ok(Value::Str(self.string()?)),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'n') => self.literal("null", Value::Null),
            Some(byte) if byte == b'-' || byte.is_ascii_digit() => self.number(),
            Some(byte) => Err(self.error(format!("认不出的字符 `{}`", byte as char))),
            None => Err(self.error("内容突然结束了")),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, Error> {
        if self.bytes[self.pos..].starts_with(word.as_bytes()) {
            self.pos += word.len();
            Ok(value)
        } else {
            Err(self.error(format!("这里应该是 `{word}`")))
        }
    }

    fn object(&mut self) -> Result<Value, Error> {
        self.expect(b'{')?;
        let mut fields = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(Value::Obj(fields));
        }
        loop {
            self.skip_space();
            if self.peek() != Some(b'"') {
                return Err(self.error("对象的键必须用双引号"));
            }
            let key = self.string()?;
            if fields.iter().any(|(name, _): &(String, Value)| name == &key) {
                return Err(self.error(format!("键 `{key}` 重复了")));
            }
            self.skip_space();
            self.expect(b':')?;
            self.skip_space();
            let value = self.value()?;
            fields.push((key, value));
            self.skip_space();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(Value::Obj(fields));
                }
                _ => return Err(self.error("对象里应该是 `,` 或者 `}`")),
            }
        }
    }

    fn array(&mut self) -> Result<Value, Error> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(Value::Arr(items));
        }
        loop {
            self.skip_space();
            items.push(self.value()?);
            self.skip_space();
            match self.peek() {
                Some(b',') => {
                    self.pos += 1;
                }
                Some(b']') => {
                    self.pos += 1;
                    return Ok(Value::Arr(items));
                }
                _ => return Err(self.error("数组里应该是 `,` 或者 `]`")),
            }
        }
    }

    fn string(&mut self) -> Result<String, Error> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            let Some(byte) = self.peek() else {
                return Err(self.error("字符串没有收尾的引号"));
            };
            self.pos += 1;
            match byte {
                b'"' => return Ok(out),
                // 控制字符在 JSON 字符串里必须转义：配置文件里混进一个裸 TAB，后面所有偏移都会错。
                byte if byte < 0x20 => {
                    return Err(self.error("字符串里有未转义的控制字符"))
                }
                b'\\' => out.push(self.escape()?),
                byte => {
                    // 非 ASCII 在 UTF-8 里是多字节的，逐字节 push 会把它切碎。
                    let start = self.pos - 1;
                    let rest = &self.bytes[start..];
                    let width = utf8_width(byte);
                    if width == 0 || rest.len() < width {
                        return Err(self.error("字符串里有坏的 UTF-8"));
                    }
                    match std::str::from_utf8(&rest[..width]) {
                        Ok(chunk) => out.push_str(chunk),
                        Err(_) => return Err(self.error("字符串里有坏的 UTF-8")),
                    }
                    self.pos = start + width;
                }
            }
        }
    }

    fn escape(&mut self) -> Result<char, Error> {
        let Some(byte) = self.peek() else {
            return Err(self.error("转义符后面没有东西"));
        };
        self.pos += 1;
        let ch = match byte {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let code = self.hex4()?;
                // 代理对不展开：配置文件里出现 emoji 的概率为零，而「半个代理对」是静默乱码的源头。
                match char::from_u32(code) {
                    Some(ch) => ch,
                    None => return Err(self.error("\\u 后面不是合法的字符")),
                }
            }
            byte => return Err(self.error(format!("认不出的转义 `\\{}`", byte as char))),
        };
        Ok(ch)
    }

    fn hex4(&mut self) -> Result<u32, Error> {
        if self.bytes.len() < self.pos + 4 {
            return Err(self.error("\\u 后面不足四位"));
        }
        let text = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
            .map_err(|_| self.error("\\u 后面不是十六进制"))?;
        let code = u32::from_str_radix(text, 16)
            .map_err(|_| self.error("\\u 后面不是十六进制"))?;
        self.pos += 4;
        Ok(code)
    }

    fn number(&mut self) -> Result<Value, Error> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(byte) if byte.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        let text = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| self.error("数字不是合法的 UTF-8"))?;
        text.parse::<f64>()
            .map(Value::Num)
            .map_err(|_| self.error(format!("`{text}` 不是数字")))
    }
}

/// UTF-8 首字节对应的字符宽度。0 表示这不是合法的首字节。
fn utf8_width(first: u8) -> usize {
    match first {
        0x00..=0x7f => 1,
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 0,
    }
}
