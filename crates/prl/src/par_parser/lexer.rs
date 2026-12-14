//! Hand-written lexer for `.par` grammar files.
//!
//! Tokens: identifiers, keywords (`%start`, `%title`, ...), literals
//! (string, raw string, regex), and punctuation. Comments (`//`, `/* */`)
//! and whitespace are skipped.

/// Token kinds produced by the grammar-file lexer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenKind {
    /// An identifier: `[a-zA-Z_][a-zA-Z0-9_]*`
    Ident(String),
    /// A directive keyword like `%start`.
    Directive(&'static str),
    /// A double-quoted string with escapes resolved.
    Str(String),
    /// A single-quoted raw string.
    RawStr(String),
    /// A `/regex/` literal.
    Regex(String),
    /// `::`
    DoubleColon,
    /// `:`
    Colon,
    /// `;`
    Semicolon,
    /// `|`
    Pipe,
    /// `(`
    LParen,
    /// `)`
    RParen,
    /// `[`
    LBracket,
    /// `]`
    RBracket,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    /// `<`
    Lt,
    /// `>`
    Gt,
    /// `@`
    At,
    /// `^`
    Caret,
    /// `,`
    Comma,
    /// `=`
    Equ,
    /// `?=` positive lookahead
    PosLookahead,
    /// `?!` negative lookahead
    NegLookahead,
    /// `%%` grammar-section separator
    PercentPercent,
    /// End of file.
    Eof,
}

impl TokenKind {
    /// A short description used in error messages.
    pub fn describe(&self) -> String {
        match self {
            TokenKind::Ident(s) => format!("identifier '{s}'"),
            TokenKind::Directive(d) => format!("directive '{d}'"),
            TokenKind::Str(_) => "string literal".to_string(),
            TokenKind::RawStr(_) => "raw string literal".to_string(),
            TokenKind::Regex(_) => "regex literal".to_string(),
            TokenKind::DoubleColon => "'::'".to_string(),
            TokenKind::Colon => "':'".to_string(),
            TokenKind::Semicolon => "';'".to_string(),
            TokenKind::Pipe => "'|'".to_string(),
            TokenKind::LParen => "'('".to_string(),
            TokenKind::RParen => "')'".to_string(),
            TokenKind::LBracket => "'['".to_string(),
            TokenKind::RBracket => "']'".to_string(),
            TokenKind::LBrace => "'{'".to_string(),
            TokenKind::RBrace => "'}'".to_string(),
            TokenKind::Lt => "'<'".to_string(),
            TokenKind::Gt => "'>'".to_string(),
            TokenKind::At => "'@'".to_string(),
            TokenKind::Caret => "'^'".to_string(),
            TokenKind::Comma => "','".to_string(),
            TokenKind::Equ => "'='".to_string(),
            TokenKind::PosLookahead => "'?='".to_string(),
            TokenKind::NegLookahead => "'?!'".to_string(),
            TokenKind::PercentPercent => "'%%'".to_string(),
            TokenKind::Eof => "end of file".to_string(),
        }
    }
}

/// A lexed token with its byte span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// The token kind.
    pub kind: TokenKind,
    /// Start byte offset.
    pub start: usize,
    /// End byte offset (exclusive).
    pub end: usize,
}

/// Maps directive names to their static token kind.
const DIRECTIVES: &[(&str, TokenKind)] = &[
    ("start", TokenKind::Directive("%start")),
    ("title", TokenKind::Directive("%title")),
    ("comment", TokenKind::Directive("%comment")),
    ("user_type", TokenKind::Directive("%user_type")),
    ("nt_type", TokenKind::Directive("%nt_type")),
    ("t_type", TokenKind::Directive("%t_type")),
    ("grammar_type", TokenKind::Directive("%grammar_type")),
    ("line_comment", TokenKind::Directive("%line_comment")),
    ("block_comment", TokenKind::Directive("%block_comment")),
    (
        "auto_newline_off",
        TokenKind::Directive("%auto_newline_off"),
    ),
    ("auto_ws_off", TokenKind::Directive("%auto_ws_off")),
    ("skip", TokenKind::Directive("%skip")),
    ("on", TokenKind::Directive("%on")),
    ("enter", TokenKind::Directive("%enter")),
    ("push", TokenKind::Directive("%push")),
    ("pop", TokenKind::Directive("%pop")),
    ("allow_unmatched", TokenKind::Directive("%allow_unmatched")),
    ("scanner", TokenKind::Directive("%scanner")),
];

/// Lexes a `.par` grammar file into a vector of tokens.
///
/// Whitespace and comments (`//` line comments, `/* */` block comments) are
/// skipped. Unterminated literals or stray characters produce an error.
pub fn lex(input: &str) -> Result<Vec<Token>, LexError> {
    let bytes = input.as_bytes();
    let mut pos = 0;
    let mut tokens = Vec::new();

    while pos < bytes.len() {
        let c = bytes[pos];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => pos += 1,
            b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'/' => {
                // Line comment
                pos += 2;
                while pos < bytes.len() && bytes[pos] != b'\n' {
                    pos += 1;
                }
            }
            b'/' if pos + 1 < bytes.len() && bytes[pos + 1] == b'*' => {
                // Block comment (with nesting support)
                pos += 2;
                let mut depth = 1;
                while pos < bytes.len() && depth > 0 {
                    if pos + 1 < bytes.len() && bytes[pos] == b'*' && bytes[pos + 1] == b'/' {
                        depth -= 1;
                        pos += 2;
                    } else if pos + 1 < bytes.len() && bytes[pos] == b'/' && bytes[pos + 1] == b'*'
                    {
                        depth += 1;
                        pos += 2;
                    } else {
                        pos += 1;
                    }
                }
                if depth > 0 {
                    return Err(LexError {
                        offset: pos,
                        message: "unterminated block comment".to_string(),
                    });
                }
            }
            b'"' => {
                let (tok, next) = lex_quoted(input, pos, '"', TokenKind::Str)?;
                tokens.push(tok);
                pos = next;
            }
            b'\'' => {
                let (tok, next) = lex_quoted(input, pos, '\'', TokenKind::RawStr)?;
                tokens.push(tok);
                pos = next;
            }
            b'/' => {
                let (tok, next) = lex_regex(input, pos)?;
                tokens.push(tok);
                pos = next;
            }
            b'%' if pos + 1 < bytes.len() && bytes[pos + 1] == b'%' => {
                tokens.push(Token {
                    kind: TokenKind::PercentPercent,
                    start: pos,
                    end: pos + 2,
                });
                pos += 2;
            }
            b'%' => {
                // Directive: %name
                let start = pos;
                pos += 1;
                let name_start = pos;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                let name = &input[name_start..pos];
                let kind = DIRECTIVES
                    .iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, k)| k.clone())
                    .ok_or_else(|| LexError {
                        offset: start,
                        message: format!("unknown directive '%{name}'"),
                    })?;
                tokens.push(Token {
                    kind,
                    start,
                    end: pos,
                });
            }
            b'?' if pos + 1 < bytes.len() && bytes[pos + 1] == b'=' => {
                tokens.push(Token {
                    kind: TokenKind::PosLookahead,
                    start: pos,
                    end: pos + 2,
                });
                pos += 2;
            }
            b'?' if pos + 1 < bytes.len() && bytes[pos + 1] == b'!' => {
                tokens.push(Token {
                    kind: TokenKind::NegLookahead,
                    start: pos,
                    end: pos + 2,
                });
                pos += 2;
            }
            b':' if pos + 1 < bytes.len() && bytes[pos + 1] == b':' => {
                tokens.push(Token {
                    kind: TokenKind::DoubleColon,
                    start: pos,
                    end: pos + 2,
                });
                pos += 2;
            }
            b':' => {
                tokens.push(Token {
                    kind: TokenKind::Colon,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b';' => {
                tokens.push(Token {
                    kind: TokenKind::Semicolon,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'|' => {
                tokens.push(Token {
                    kind: TokenKind::Pipe,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'(' => {
                tokens.push(Token {
                    kind: TokenKind::LParen,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b')' => {
                tokens.push(Token {
                    kind: TokenKind::RParen,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'[' => {
                tokens.push(Token {
                    kind: TokenKind::LBracket,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b']' => {
                tokens.push(Token {
                    kind: TokenKind::RBracket,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'{' => {
                tokens.push(Token {
                    kind: TokenKind::LBrace,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'}' => {
                tokens.push(Token {
                    kind: TokenKind::RBrace,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'<' => {
                tokens.push(Token {
                    kind: TokenKind::Lt,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'>' => {
                tokens.push(Token {
                    kind: TokenKind::Gt,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'@' => {
                tokens.push(Token {
                    kind: TokenKind::At,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'^' => {
                tokens.push(Token {
                    kind: TokenKind::Caret,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b',' => {
                tokens.push(Token {
                    kind: TokenKind::Comma,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            b'=' => {
                tokens.push(Token {
                    kind: TokenKind::Equ,
                    start: pos,
                    end: pos + 1,
                });
                pos += 1;
            }
            c if c.is_ascii_alphabetic() || c == b'_' => {
                let start = pos;
                pos += 1;
                while pos < bytes.len()
                    && (bytes[pos].is_ascii_alphanumeric() || bytes[pos] == b'_')
                {
                    pos += 1;
                }
                tokens.push(Token {
                    kind: TokenKind::Ident(input[start..pos].to_string()),
                    start,
                    end: pos,
                });
            }
            _ => {
                return Err(LexError {
                    offset: pos,
                    message: format!("unexpected character '{}'", c as char),
                });
            }
        }
    }

    tokens.push(Token {
        kind: TokenKind::Eof,
        start: input.len(),
        end: input.len(),
    });
    Ok(tokens)
}

/// Lexes a quoted string (`"..."` or `'...'`) starting at `start`.
///
/// The content between the delimiters is kept **verbatim** — no escape
/// resolution. This matches parol's semantics: the content is later
/// interpreted by the regex engine (Legacy/Regex kinds) or escaped as
/// literal text (Raw kind). An escaped character (`\X`) does not terminate
/// the string.
fn lex_quoted(
    input: &str,
    start: usize,
    quote: char,
    kind_for: fn(String) -> TokenKind,
) -> Result<(Token, usize), LexError> {
    let bytes = input.as_bytes();
    let mut pos = start + 1;
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if pos + 1 < bytes.len() => {
                // Escaped character: skip both bytes
                pos += 2;
            }
            b if b == quote as u8 => {
                let value = input[start + 1..pos].to_string();
                return Ok((
                    Token {
                        kind: kind_for(value),
                        start,
                        end: pos + 1,
                    },
                    pos + 1,
                ));
            }
            _ => {
                // Advance by one UTF-8 character
                let ch = input[pos..].chars().next().unwrap();
                pos += ch.len_utf8();
            }
        }
    }
    Err(LexError {
        offset: start,
        message: format!(
            "unterminated {} literal",
            if quote == '"' { "string" } else { "raw string" }
        ),
    })
}

/// Lexes a `/regex/` literal starting at `start_pos`.
///
/// The content between the delimiters is kept verbatim. An escaped
/// character (`\X`) does not terminate the regex.
fn lex_regex(input: &str, start_pos: usize) -> Result<(Token, usize), LexError> {
    let bytes = input.as_bytes();
    let start = start_pos;
    let mut pos = start + 1; // skip leading /
    while pos < bytes.len() {
        match bytes[pos] {
            b'\\' if pos + 1 < bytes.len() => {
                pos += 2;
            }
            b'/' => {
                let value = input[start + 1..pos].to_string();
                return Ok((
                    Token {
                        kind: TokenKind::Regex(value),
                        start,
                        end: pos + 1,
                    },
                    pos + 1,
                ));
            }
            _ => {
                let ch = input[pos..].chars().next().unwrap();
                pos += ch.len_utf8();
            }
        }
    }
    Err(LexError {
        offset: start,
        message: "unterminated regex literal".to_string(),
    })
}

/// A lexing error with byte offset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexError {
    /// Byte offset of the error.
    pub offset: usize,
    /// Description of the problem.
    pub message: String,
}

impl std::fmt::Display for LexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "lex error at offset {}: {}", self.offset, self.message)
    }
}

impl std::error::Error for LexError {}
