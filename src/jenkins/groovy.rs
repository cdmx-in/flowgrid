//! A reader for the regular part of Groovy that declarative pipelines are written in:
//! `name args { block }`, strings, lists and named arguments. It never runs anything and never
//! evaluates anything. What it cannot read becomes `Unparsed` or `Complex`, and the caller
//! must treat that as "do not guess".

/// A script bigger than this is not read.
pub const MAX_BYTES: usize = 256 * 1024;
const MAX_TOKENS: usize = 100_000;
const MAX_DEPTH: usize = 40;

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub line: u32,
    pub message: String,
}

fn fail<T>(line: u32, message: &str) -> Result<T, Error> {
    Err(Error {
        line,
        message: message.to_owned(),
    })
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Ident(String),
    Str { value: String, interpolated: bool },
    Num(String),
    Punct(char),
    Newline,
}

#[derive(Debug, Clone, PartialEq)]
struct Token {
    tok: Tok,
    line: u32,
}

fn ident_start(c: char) -> bool {
    c.is_ascii_alphabetic() || c == '_' || c == '$'
}

fn ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

struct Lexer {
    chars: Vec<char>,
    i: usize,
    line: u32,
}

impl Lexer {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.i + ahead).copied()
    }

    /// The text of a string, after its opening quote. Groovy's escapes are applied, so the
    /// result is what the script would have held.
    fn string(&mut self, quote: char, triple: bool) -> Result<(String, bool), Error> {
        let start = self.line;
        let mut out = String::new();
        let mut interpolated = false;
        loop {
            let Some(c) = self.peek(0) else {
                return fail(start, "a string is never closed");
            };
            if c == quote {
                if !triple {
                    self.i += 1;
                    break;
                }
                if self.peek(1) == Some(quote) && self.peek(2) == Some(quote) {
                    self.i += 3;
                    break;
                }
            }
            match c {
                '\n' if !triple => return fail(start, "a string is never closed"),
                '\\' => {
                    let Some(next) = self.peek(1) else {
                        return fail(start, "a string is never closed");
                    };
                    self.i += 2;
                    match next {
                        '\n' => self.line += 1,
                        '\r' if self.peek(0) == Some('\n') => {
                            self.i += 1;
                            self.line += 1;
                        }
                        'n' => out.push('\n'),
                        't' => out.push('\t'),
                        'r' => out.push('\r'),
                        'b' => out.push('\u{8}'),
                        'f' => out.push('\u{c}'),
                        's' => out.push(' '),
                        '\\' | '\'' | '"' | '$' => out.push(next),
                        'u' => {
                            let hex: String = self.chars.iter().skip(self.i).take(4).collect();
                            let code = (hex.len() == 4)
                                .then(|| u32::from_str_radix(&hex, 16).ok())
                                .flatten()
                                .and_then(char::from_u32);
                            let Some(code) = code else {
                                return fail(self.line, "an escape in a string is not understood");
                            };
                            self.i += 4;
                            out.push(code);
                        }
                        _ => return fail(self.line, "an escape in a string is not understood"),
                    }
                }
                '$' if quote == '"' => {
                    if self
                        .peek(1)
                        .is_some_and(|n| n == '{' || ident_start(n) && n != '$')
                    {
                        interpolated = true;
                    }
                    out.push('$');
                    self.i += 1;
                }
                _ => {
                    if c == '\n' {
                        self.line += 1;
                    }
                    out.push(c);
                    self.i += 1;
                }
            }
        }
        Ok((out, interpolated))
    }
}

fn lex(source: &str) -> Result<Vec<Token>, Error> {
    if source.len() > MAX_BYTES {
        return fail(1, "the script is larger than 256 KiB");
    }
    let mut lexer = Lexer {
        chars: source.chars().collect(),
        i: 0,
        line: 1,
    };
    let mut out: Vec<Token> = Vec::new();
    while let Some(c) = lexer.peek(0) {
        if out.len() > MAX_TOKENS {
            return fail(lexer.line, "the script has too many tokens");
        }
        let line = lexer.line;
        let mut push = |tok| out.push(Token { tok, line });
        match c {
            '\n' => {
                push(Tok::Newline);
                lexer.line += 1;
                lexer.i += 1;
            }
            ' ' | '\t' | '\r' | '\u{c}' | '\u{feff}' => lexer.i += 1,
            '/' if lexer.peek(1) == Some('/') => {
                while lexer.peek(0).is_some_and(|c| c != '\n') {
                    lexer.i += 1;
                }
            }
            '/' if lexer.peek(1) == Some('*') => {
                lexer.i += 2;
                loop {
                    match (lexer.peek(0), lexer.peek(1)) {
                        (Some('*'), Some('/')) => {
                            lexer.i += 2;
                            break;
                        }
                        (Some(c), _) => {
                            if c == '\n' {
                                lexer.line += 1;
                            }
                            lexer.i += 1;
                        }
                        (None, _) => return fail(line, "a comment is never closed"),
                    }
                }
            }
            '\'' | '"' => {
                let triple = lexer.peek(1) == Some(c) && lexer.peek(2) == Some(c);
                lexer.i += if triple { 3 } else { 1 };
                let (value, interpolated) = lexer.string(c, triple)?;
                out.push(Token {
                    tok: Tok::Str {
                        value,
                        interpolated,
                    },
                    line,
                });
            }
            c if ident_start(c) => {
                let mut word = String::new();
                while let Some(c) = lexer.peek(0) {
                    let dotted = c == '.' && lexer.peek(1).is_some_and(ident_start);
                    if ident_char(c) || dotted {
                        word.push(c);
                        lexer.i += 1;
                    } else {
                        break;
                    }
                }
                push(Tok::Ident(word));
            }
            c if c.is_ascii_digit() => {
                let mut number = String::new();
                while let Some(c) = lexer.peek(0) {
                    if !(c.is_ascii_alphanumeric() || c == '_' || c == '.') {
                        break;
                    }
                    number.push(c);
                    lexer.i += 1;
                }
                push(Tok::Num(number));
            }
            c => {
                push(Tok::Punct(c));
                lexer.i += 1;
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub name: String,
    pub args: Vec<Arg>,
    pub block: Option<Vec<Stmt>>,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Arg {
    pub name: Option<String>,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str {
        value: String,
        interpolated: bool,
    },
    Num(String),
    Word(String),
    List(Vec<Arg>),
    Call(Box<Call>),
    /// An expression, a closure, an operator: something that has to be run to be known.
    Complex,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stmt {
    Call(Call),
    Assign {
        name: String,
        value: Value,
        line: u32,
    },
    /// Tokens that are not a call: Groovy code.
    Unparsed {
        line: u32,
    },
}

impl Stmt {
    pub fn line(&self) -> u32 {
        match self {
            Stmt::Call(c) => c.line,
            Stmt::Assign { line, .. } | Stmt::Unparsed { line } => *line,
        }
    }
}

impl Call {
    /// The named argument, or else the first positional one.
    pub fn arg(&self, name: &str) -> Option<&Value> {
        self.args
            .iter()
            .find(|a| a.name.as_deref() == Some(name))
            .or_else(|| self.args.iter().find(|a| a.name.is_none()))
            .map(|a| &a.value)
    }

    /// Only the named one.
    pub fn named(&self, name: &str) -> Option<&Value> {
        self.args
            .iter()
            .find(|a| a.name.as_deref() == Some(name))
            .map(|a| &a.value)
    }

    pub fn first(&self) -> Option<&Value> {
        self.args.first().map(|a| &a.value)
    }
}

impl Value {
    /// A string that needs no evaluation.
    pub fn plain(&self) -> Option<&str> {
        match self {
            Value::Str {
                value,
                interpolated: false,
            } => Some(value),
            _ => None,
        }
    }

    /// Any string, `$x` and all.
    pub fn string(&self) -> Option<(&str, bool)> {
        match self {
            Value::Str {
                value,
                interpolated,
            } => Some((value, *interpolated)),
            _ => None,
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    i: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.i).map(|t| &t.tok)
    }

    fn line(&self) -> u32 {
        self.tokens
            .get(self.i)
            .or(self.tokens.last())
            .map_or(1, |t| t.line)
    }

    fn punct(&self, c: char) -> bool {
        self.peek() == Some(&Tok::Punct(c))
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek(), Some(Tok::Newline)) {
            self.i += 1;
        }
    }

    /// One token, or a whole balanced group if it opens one.
    fn skip_one(&mut self) {
        let mut depth = 0usize;
        while let Some(tok) = self.peek() {
            match tok {
                Tok::Punct('(' | '[' | '{') => depth += 1,
                Tok::Punct(')' | ']' | '}') => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.i += 1;
            if depth == 0 {
                break;
            }
        }
    }

    /// Statements up to the closing brace (consumed), or to the end when `top`.
    fn block(&mut self, top: bool, depth: usize) -> Result<Vec<Stmt>, Error> {
        if depth > MAX_DEPTH {
            return fail(self.line(), "blocks are nested too deeply");
        }
        let mut out = Vec::new();
        loop {
            while matches!(self.peek(), Some(Tok::Newline | Tok::Punct(';'))) {
                self.i += 1;
            }
            match self.peek() {
                None if top => return Ok(out),
                None => return fail(self.line(), "a block is never closed"),
                Some(Tok::Punct('}')) if !top => {
                    self.i += 1;
                    return Ok(out);
                }
                Some(Tok::Punct('}')) => {
                    return fail(self.line(), "a closing brace has no opening one");
                }
                Some(Tok::Ident(_)) => out.push(self.statement(depth)?),
                Some(_) => {
                    let line = self.line();
                    // Skip to the end of the line, groups whole.
                    while !matches!(self.peek(), None | Some(Tok::Newline | Tok::Punct('}'))) {
                        self.skip_one();
                    }
                    out.push(Stmt::Unparsed { line });
                }
            }
        }
    }

    fn statement(&mut self, depth: usize) -> Result<Stmt, Error> {
        let line = self.line();
        let Some(Tok::Ident(name)) = self.peek().cloned() else {
            return fail(line, "a name was expected");
        };
        self.i += 1;
        // `NAME = value`, not `NAME == value`.
        if self.punct('=') && self.tokens.get(self.i + 1).map(|t| &t.tok) != Some(&Tok::Punct('='))
        {
            self.i += 1;
            let value = self.value(depth)?;
            return Ok(self.finish_line(Stmt::Assign { name, value, line }));
        }
        let mut args = Vec::new();
        if self.punct('(') {
            self.i += 1;
            args = self.arguments(Some(')'), depth)?;
        } else if matches!(
            self.peek(),
            Some(Tok::Str { .. } | Tok::Num(_) | Tok::Ident(_) | Tok::Punct('[' | '-' | '!' | '('))
        ) {
            args = self.arguments(None, depth)?;
        }
        let block = if self.punct('{') {
            self.i += 1;
            Some(self.block(false, depth + 1)?)
        } else {
            None
        };
        let stmt = Stmt::Call(Call {
            name,
            args,
            block,
            line,
        });
        Ok(self.finish_line(stmt))
    }

    /// Anything left on the line is code this reader does not follow: `a.b().c`, `x ? y : z`.
    fn finish_line(&mut self, stmt: Stmt) -> Stmt {
        let line = stmt.line();
        let mut extra = false;
        while !matches!(
            self.peek(),
            None | Some(Tok::Newline | Tok::Punct(';' | '}'))
        ) {
            extra = true;
            self.skip_one();
        }
        if extra { Stmt::Unparsed { line } } else { stmt }
    }

    /// Arguments up to `close`, or up to the end of the line when `None`.
    fn arguments(&mut self, close: Option<char>, depth: usize) -> Result<Vec<Arg>, Error> {
        if depth > MAX_DEPTH {
            return fail(self.line(), "expressions are nested too deeply");
        }
        let mut out = Vec::new();
        loop {
            if close.is_some() {
                self.skip_newlines();
            }
            match (self.peek(), close) {
                (None, Some(_)) => return fail(self.line(), "a bracket is never closed"),
                (None | Some(Tok::Newline | Tok::Punct('{' | '}' | ';')), None) => break,
                (Some(Tok::Punct(c)), Some(close)) if *c == close => {
                    self.i += 1;
                    break;
                }
                (Some(Tok::Punct(':')), Some(']')) => {
                    // `[:]`, the empty map.
                    self.i += 1;
                    continue;
                }
                _ => {}
            }
            let named = match (self.peek(), self.tokens.get(self.i + 1).map(|t| &t.tok)) {
                (Some(Tok::Ident(n)), Some(Tok::Punct(':'))) => Some(n.clone()),
                (Some(Tok::Str { value, .. }), Some(Tok::Punct(':'))) => Some(value.clone()),
                _ => None,
            };
            if named.is_some() {
                self.i += 2;
            }
            let value = self.value(depth + 1)?;
            out.push(Arg { name: named, value });
            if close.is_some() {
                self.skip_newlines();
            }
            if self.punct(',') {
                self.i += 1;
            } else if !(close.is_some_and(|c| self.punct(c)) || close.is_none()) {
                // Something else follows a value inside brackets.
                self.skip_one();
                if let Some(last) = out.last_mut() {
                    last.value = Value::Complex;
                }
            } else if close.is_none()
                && !matches!(
                    self.peek(),
                    None | Some(Tok::Newline | Tok::Punct('{' | '}' | ';'))
                )
            {
                // `sh 'a' 'b'`, `echo x + y`: not one plain value.
                if let Some(last) = out.last_mut() {
                    last.value = Value::Complex;
                }
                while !matches!(
                    self.peek(),
                    None | Some(Tok::Newline | Tok::Punct('{' | '}' | ';' | ','))
                ) {
                    self.skip_one();
                }
                if self.punct(',') {
                    self.i += 1;
                }
            }
        }
        Ok(out)
    }

    fn value(&mut self, depth: usize) -> Result<Value, Error> {
        if depth > MAX_DEPTH {
            return fail(self.line(), "expressions are nested too deeply");
        }
        let line = self.line();
        let first = match self.peek().cloned() {
            Some(Tok::Str {
                value,
                interpolated,
            }) => {
                self.i += 1;
                Value::Str {
                    value,
                    interpolated,
                }
            }
            Some(Tok::Num(number)) => {
                self.i += 1;
                Value::Num(number)
            }
            Some(Tok::Ident(word)) => {
                self.i += 1;
                if self.punct('(') {
                    self.i += 1;
                    let args = self.arguments(Some(')'), depth + 1)?;
                    let block = if self.punct('{') {
                        self.i += 1;
                        Some(self.block(false, depth + 1)?)
                    } else {
                        None
                    };
                    Value::Call(Box::new(Call {
                        name: word,
                        args,
                        block,
                        line,
                    }))
                } else {
                    Value::Word(word)
                }
            }
            Some(Tok::Punct('[')) => {
                self.i += 1;
                Value::List(self.arguments(Some(']'), depth + 1)?)
            }
            Some(Tok::Punct('{' | '(')) => {
                self.skip_one();
                Value::Complex
            }
            Some(Tok::Punct(_)) => {
                self.skip_one();
                Value::Complex
            }
            _ => Value::Complex,
        };
        // An operator after the value makes it an expression.
        if matches!(
            self.peek(),
            Some(Tok::Punct(
                '+' | '-' | '*' | '/' | '%' | '?' | '<' | '>' | '&' | '|' | '=' | '.'
            ))
        ) {
            while !matches!(
                self.peek(),
                None | Some(Tok::Newline | Tok::Punct(',' | ')' | ']' | '}' | ';'))
            ) {
                self.skip_one();
            }
            return Ok(Value::Complex);
        }
        Ok(first)
    }
}

/// The statements of a script. An error means the text is not something to interpret.
pub fn parse(source: &str) -> Result<Vec<Stmt>, Error> {
    let tokens = lex(source)?;
    Parser { tokens, i: 0 }.block(true, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(stmts: &[Stmt], index: usize) -> &Call {
        match &stmts[index] {
            Stmt::Call(c) => c,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn strings_have_groovys_meaning() {
        let src =
            "sh '''a\\\nb\n  c\\\\d\\'e'''\nsh 'x\\ny'\nsh \"a $b \\$c\"\nsh \"plain \\\"q\\\"\"\n";
        let stmts = parse(src).unwrap();
        let text = |i| {
            call(&stmts, i)
                .first()
                .and_then(Value::string)
                .map(|(s, i)| (s.to_owned(), i))
        };
        assert_eq!(text(0), Some(("ab\n  c\\d'e".into(), false)));
        assert_eq!(text(1), Some(("x\ny".into(), false)));
        assert_eq!(text(2), Some(("a $b $c".into(), true)));
        assert_eq!(text(3), Some(("plain \"q\"".into(), false)));
    }

    #[test]
    fn a_pipeline_reads_as_calls_and_blocks() {
        let src = r#"
pipeline {
  agent { docker { image 'node:20' } }
  environment { A = 'x'; B = credentials('id') }
  options { timeout(time: 30, unit: 'MINUTES') }
  stages {
    stage('Build') { steps { sh 'make' } } // done
    stage('T') { when { branch 'main' } steps { echo "hi ${env.X}" } }
  }
}"#;
        let stmts = parse(src).unwrap();
        let pipeline = call(&stmts, 0);
        assert_eq!(pipeline.name, "pipeline");
        let body = pipeline.block.as_ref().unwrap();
        let env = call(body, 1).block.as_ref().unwrap();
        assert!(matches!(&env[0], Stmt::Assign { name, .. } if name == "A"));
        assert!(
            matches!(&env[1], Stmt::Assign { value: Value::Call(c), .. } if c.name == "credentials")
        );
        let timeout = &call(call(body, 2).block.as_ref().unwrap(), 0).args;
        assert_eq!(timeout[0].name.as_deref(), Some("time"));
        let stage = call(call(body, 3).block.as_ref().unwrap(), 0);
        assert_eq!(stage.name, "stage");
    }

    #[test]
    fn code_is_not_guessed_at() {
        let stmts = parse(
            "def x = foo(1)\nif (a) { sh 'x' } else { sh 'y' }\nx.each { sh it }\nsh 'a' + b\n",
        )
        .unwrap();
        assert!(matches!(stmts[0], Stmt::Call(_) | Stmt::Unparsed { .. }));
        // The last one has an operator: not a plain string.
        let last = call(&stmts, stmts.len() - 1);
        assert_eq!(last.name, "sh");
        assert_eq!(last.first(), Some(&Value::Complex));
        assert!(stmts.iter().any(|s| matches!(s, Stmt::Unparsed { .. })));
    }

    #[test]
    fn hostile_text_ends_in_an_error_or_a_tree() {
        for src in [
            "sh 'never closed",
            "sh '''never closed",
            "a { b { c {",
            "}",
            "sh 'bad \\q escape'",
            "/* never closed",
            "sh \"\\uZZZZ\"",
        ] {
            assert!(parse(src).is_err(), "{src}");
        }
        let deep = "a { ".repeat(5000);
        assert!(parse(&deep).is_err());
        let deep = "f(".repeat(5000);
        assert!(parse(&deep).is_err());
        let deep = "x = [".repeat(5000);
        assert!(parse(&deep).is_err());
        assert!(parse(&"x ".repeat(MAX_BYTES)).is_err());
        let _ = parse(&"\u{0}\u{7f}\u{feff}'\"{}()[]".repeat(100));
    }
}
