//! Tokenizer for `.blu` files with exact file/line/column spans.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Span {
    pub file: String,
    pub line: usize,
    pub col: usize,
    pub end_line: usize,
    pub end_col: usize,
}

impl Span {
    pub fn new(
        file: impl Into<String>,
        line: usize,
        col: usize,
        end_line: usize,
        end_col: usize,
    ) -> Self {
        Self {
            file: file.into(),
            line,
            col,
            end_line,
            end_col,
        }
    }

    pub fn merge(&self, other: &Span) -> Span {
        Span {
            file: self.file.clone(),
            line: self.line,
            col: self.col,
            end_line: other.end_line,
            end_col: other.end_col,
        }
    }
}

impl fmt::Display for Span {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.col)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum TokenKind {
    Ident(String),
    StringLit(String),
    Number(f64),
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    LParen,
    RParen,
    Comma,
    Colon,
    Dot,
    DotDot,
    At,
    Eq,
    EqEq,
    NotEq,
    TildeEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Amp,
    Newline,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub kind: TokenKind,
    pub span: Span,
}

#[derive(Debug, Clone)]
pub struct LexError {
    pub span: Span,
    pub message: String,
}

pub fn tokenize(file: &str, src: &str) -> Result<Vec<Token>, LexError> {
    let bytes = src.as_bytes();
    let mut pos = 0usize;
    let mut line = 1usize;
    let mut col = 1usize;
    let mut tokens = Vec::new();

    while pos < bytes.len() {
        let b = bytes[pos];
        match b {
            b' ' | b'\t' | b'\r' => {
                pos += 1;
                col += 1;
            }
            b'\n' => {
                let sp = Span::new(file, line, col, line, col + 1);
                tokens.push(Token {
                    kind: TokenKind::Newline,
                    span: sp,
                });
                pos += 1;
                line += 1;
                col = 1;
            }
            b'#' => {
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                    col += 1;
                }
            }
            b'{' => {
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'}' => {
                tokens.push(Token {
                    kind: TokenKind::RBrace,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'[' => {
                tokens.push(Token {
                    kind: TokenKind::LBracket,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b']' => {
                tokens.push(Token {
                    kind: TokenKind::RBracket,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b',' => {
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b':' => {
                tokens.push(Token {
                    kind: TokenKind::Colon,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'@' => {
                tokens.push(Token {
                    kind: TokenKind::At,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'+' => {
                tokens.push(Token {
                    kind: TokenKind::Plus,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'*' => {
                tokens.push(Token {
                    kind: TokenKind::Star,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'&' => {
                tokens.push(Token {
                    kind: TokenKind::Amp,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'.' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'.' {
                    tokens.push(Token {
                        kind: TokenKind::DotDot,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Dot,
                        span: Span::new(file, line, col, line, col + 1),
                    });
                    pos += 1;
                    col += 1;
                }
            }
            b'=' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::EqEq,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Eq,
                        span: Span::new(file, line, col, line, col + 1),
                    });
                    pos += 1;
                    col += 1;
                }
            }
            b'!' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::NotEq,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    return Err(LexError {
                        span: Span::new(file, line, col, line, col + 1),
                        message: "unexpected '!', expected '!='".to_string(),
                    });
                }
            }
            b'~' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::TildeEq,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    return Err(LexError {
                        span: Span::new(file, line, col, line, col + 1),
                        message: "unexpected '~', expected '~='".to_string(),
                    });
                }
            }
            b'<' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::Le,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Lt,
                        span: Span::new(file, line, col, line, col + 1),
                    });
                    pos += 1;
                    col += 1;
                }
            }
            b'>' => {
                if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' {
                    tokens.push(Token {
                        kind: TokenKind::Ge,
                        span: Span::new(file, line, col, line, col + 2),
                    });
                    pos += 2;
                    col += 2;
                } else {
                    tokens.push(Token {
                        kind: TokenKind::Gt,
                        span: Span::new(file, line, col, line, col + 1),
                    });
                    pos += 1;
                    col += 1;
                }
            }
            b'-' => {
                tokens.push(Token {
                    kind: TokenKind::Minus,
                    span: Span::new(file, line, col, line, col + 1),
                });
                pos += 1;
                col += 1;
            }
            b'"' => {
                let start_line = line;
                let start_col = col;
                pos += 1;
                col += 1;
                let mut val = String::new();
                let mut closed = false;
                while pos < bytes.len() {
                    let c = bytes[pos];
                    if c == b'"' {
                        pos += 1;
                        col += 1;
                        closed = true;
                        break;
                    }
                    if c == b'\n' {
                        return Err(LexError {
                            span: Span::new(file, start_line, start_col, line, col),
                            message: "unterminated string literal".to_string(),
                        });
                    }
                    if c == b'\\' {
                        pos += 1;
                        col += 1;
                        if pos >= bytes.len() {
                            return Err(LexError {
                                span: Span::new(file, start_line, start_col, line, col),
                                message: "unterminated escape in string literal".to_string(),
                            });
                        }
                        match bytes[pos] {
                            b'"' => val.push('"'),
                            b'\\' => val.push('\\'),
                            b'n' => val.push('\n'),
                            b't' => val.push('\t'),
                            other => {
                                return Err(LexError {
                                    span: Span::new(file, line, col, line, col + 1),
                                    message: format!("unknown escape '\\{}'", other as char),
                                });
                            }
                        }
                        pos += 1;
                        col += 1;
                    } else {
                        let s = std::str::from_utf8(&bytes[pos..]).map_err(|_| LexError {
                            span: Span::new(file, line, col, line, col + 1),
                            message: "invalid UTF-8 in source".to_string(),
                        })?;
                        let ch = s.chars().next().unwrap();
                        val.push(ch);
                        pos += ch.len_utf8();
                        col += 1;
                    }
                }
                if !closed {
                    return Err(LexError {
                        span: Span::new(file, start_line, start_col, line, col),
                        message: "unterminated string literal".to_string(),
                    });
                }
                tokens.push(Token {
                    kind: TokenKind::StringLit(val),
                    span: Span::new(file, start_line, start_col, line, col),
                });
            }
            b'0'..=b'9' => {
                let start = pos;
                let start_col = col;
                while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                    pos += 1;
                    col += 1;
                }
                if pos < bytes.len()
                    && bytes[pos] == b'.'
                    && !(pos + 1 < bytes.len() && bytes[pos + 1] == b'.')
                {
                    pos += 1;
                    col += 1;
                    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        pos += 1;
                        col += 1;
                    }
                }
                if pos < bytes.len() && matches!(bytes[pos], b'e' | b'E') {
                    let save_pos = pos;
                    let save_col = col;
                    pos += 1;
                    col += 1;
                    if pos < bytes.len() && matches!(bytes[pos], b'+' | b'-') {
                        pos += 1;
                        col += 1;
                    }
                    if pos < bytes.len() && bytes[pos].is_ascii_digit() {
                        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
                            pos += 1;
                            col += 1;
                        }
                    } else {
                        pos = save_pos;
                        col = save_col;
                    }
                }
                let text = &src[start..pos];
                let num: f64 = text.parse().map_err(|_| LexError {
                    span: Span::new(file, line, start_col, line, col),
                    message: format!("invalid number literal '{text}'"),
                })?;
                tokens.push(Token {
                    kind: TokenKind::Number(num),
                    span: Span::new(file, line, start_col, line, col),
                });
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = pos;
                let start_col = col;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_' || bytes[pos] == b'-')
                {
                    // Allow hyphen only inside identifier like `low-poly` when followed by alpha,
                    // NOT when acting as set-difference `a - b` (spaces) or `a-b`? Wait: keep '-' as Minus
                    // except for known hyphenated keywords? Better: don't allow '-' in identifiers except
                    // handle `low-poly` in parser! That avoids breaking `a-b` set difference.
                    if bytes[pos] == b'-' {
                        break;
                    }
                    pos += 1;
                    col += 1;
                }
                let text = src[start..pos].to_string();
                tokens.push(Token {
                    kind: TokenKind::Ident(text),
                    span: Span::new(file, line, start_col, line, col),
                });
            }
            other => {
                return Err(LexError {
                    span: Span::new(file, line, col, line, col + 1),
                    message: format!("unexpected character '{}'", other as char),
                });
            }
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        span: Span::new(file, line, col, line, col),
    });
    Ok(tokens)
}
