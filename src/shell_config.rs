use crate::error::{Error, Result};
use std::{collections::HashMap, fs, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Scalar(String),
    Array(Vec<String>),
}

pub type Vars = HashMap<String, Value>;

/// Missing files are skipped, later files override earlier ones.
pub fn read_files(paths: &[String]) -> Result<Vars> {
    let mut vars = HashMap::new();

    for path in paths {
        let path = PathBuf::from(path);

        if !path.is_file() {
            continue;
        }

        let content = fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        vars.extend(parse(&content));
    }

    Ok(vars)
}

/// An array used as a scalar gives its first item, as in bash.
pub fn scalar(vars: &Vars, k: &str) -> Option<String> {
    match vars.get(k)? {
        Value::Scalar(s) => Some(s.clone()),
        Value::Array(a) => a.first().cloned(),
    }
}

#[derive(Debug, PartialEq)]
enum Token {
    Word(String),

    /// `(` right after `NAME=`, starting an array.
    Open,

    Close,
    End,
}

fn tokenize(src: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut chars = src.chars().peekable();
    let mut word = String::new();
    let mut in_word = false;

    let flush = |word: &mut String, in_word: &mut bool, tokens: &mut Vec<Token>| {
        if *in_word {
            tokens.push(Token::Word(std::mem::take(word)));
            *in_word = false;
        }
    };

    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_word = true;

                for c in chars.by_ref() {
                    if c == '\'' {
                        break;
                    }

                    word.push(c);
                }
            }

            '"' => {
                in_word = true;

                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,

                        '\\' => match chars.peek() {
                            Some(&n @ ('"' | '\\' | '$' | '`')) => {
                                word.push(n);
                                chars.next();
                            }

                            Some('\n') => {
                                chars.next();
                            }

                            _ => word.push('\\'),
                        },

                        c => word.push(c),
                    }
                }
            }

            '\\' => {
                in_word = true;

                match chars.next() {
                    Some('\n') | None => {}
                    Some(n) => word.push(n),
                }
            }

            '#' if !in_word => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }

                tokens.push(Token::End);
            }

            '\n' | ';' => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::End);
            }

            '(' if in_word && word.ends_with('=') => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::Open);
            }

            ')' => {
                flush(&mut word, &mut in_word, &mut tokens);
                tokens.push(Token::Close);
            }

            c if c.is_whitespace() => flush(&mut word, &mut in_word, &mut tokens),

            c => {
                in_word = true;
                word.push(c);
            }
        }
    }

    flush(&mut word, &mut in_word, &mut tokens);

    tokens
}

fn is_name(s: &str) -> bool {
    let mut it = s.chars();

    matches!(it.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && it.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Reads variable assignments of a bash config file (as omgf `source`s it)
/// without running it: `NAME=value`, `export`/`declare`/`readonly` prefixes and
/// arrays `NAME=("a b" c)`. Commands are skipped and no expansions are performed.
pub fn parse(src: &str) -> Vec<(String, Value)> {
    let mut out = Vec::new();
    let mut tokens = tokenize(src).into_iter().peekable();

    while let Some(tok) = tokens.next() {
        let Token::Word(w) = tok else { continue };

        if matches!(w.as_str(), "export" | "declare" | "typeset" | "readonly" | "local")
            || w.starts_with('-')
        {
            continue;
        }

        let Some((name, value)) = w.split_once('=') else {
            while let Some(t) = tokens.peek() {
                if *t == Token::End {
                    break;
                }

                tokens.next();
            }

            continue;
        };

        if !is_name(name) {
            continue;
        }

        if value.is_empty() && tokens.peek() == Some(&Token::Open) {
            tokens.next();

            let mut items = Vec::new();

            for t in tokens.by_ref() {
                match t {
                    Token::Word(i) => items.push(i),
                    Token::Close => break,
                    _ => {}
                }
            }

            out.push((name.to_owned(), Value::Array(items)));
        } else {
            out.push((name.to_owned(), Value::Scalar(value.to_owned())));
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_user_config() {
        let src = "# Configuration file for OMGF\n\ndeclare -a SELF_RUNNED_INSTANCES=(\"git.example.local gitlab\")\n";

        assert_eq!(
            parse(src),
            vec![(
                "SELF_RUNNED_INSTANCES".to_owned(),
                Value::Array(vec!["git.example.local gitlab".to_owned()])
            )]
        );
    }

    #[test]
    fn parses_scalars_and_multiline() {
        let src = "OMGF_DEV=develop; export OMGF_ORIGIN='up stream'\nOMGF_CHANGELOG_HEADER=\"# A\nB \\\"q\\\"\" # c\necho hi there\nX=(a 'b c'\n d)\n";

        assert_eq!(
            parse(src),
            vec![
                ("OMGF_DEV".to_owned(), Value::Scalar("develop".into())),
                ("OMGF_ORIGIN".to_owned(), Value::Scalar("up stream".into())),
                ("OMGF_CHANGELOG_HEADER".to_owned(), Value::Scalar("# A\nB \"q\"".into())),
                ("X".to_owned(), Value::Array(vec!["a".into(), "b c".into(), "d".into()])),
            ]
        );
    }
}
