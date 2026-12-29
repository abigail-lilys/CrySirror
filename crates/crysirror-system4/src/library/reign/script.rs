//! The texts that describe effects: objects with fields `key = values`.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Token {
    Word(String),
    Quoted(String),
    Mark(char),
}
impl Token {
    fn number(&self) -> Option<f32> {
        let Self::Word(word) = self else { return None };
        word.parse().ok().filter(|n: &f32| n.is_finite())
    }
}
pub(super) type Values = [Token];
#[derive(Debug, Default, PartialEq)]
pub(super) struct Fields {
    pub(super) name: String,
    pub(super) fields: Vec<(String, Vec<Token>)>,
}
/// What stands outside of the objects, and the objects.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Script {
    pub(super) outside: Fields,
    pub(super) objects: Vec<Fields>,
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        let marks = |c: char| "{}[](),=\"".contains(c) || c.is_whitespace() || c == '\0';
        if let Some(comment) = rest.strip_prefix("//") {
            rest = comment.find('\n').map_or("", |end| &comment[end..]);
        } else if first == '"' {
            let (inside, after) = rest[1..].split_once('"')?;
            out.push(Token::Quoted(inside.to_owned()));
            rest = after;
        } else if marks(first) {
            out.push(Token::Mark(first));
            rest = &rest[first.len_utf8()..];
        } else {
            let (word, after) = rest.split_at(rest.find(marks).unwrap_or(rest.len()));
            out.push(if word == "+" {
                Token::Mark('+')
            } else {
                Token::Word(word.to_owned())
            });
            rest = after;
        }
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\0');
    }
    Some(out)
}
impl Script {
    pub(super) fn parse(text: &str) -> Option<Self> {
        let tokens = tokens(text)?;
        let equals = Token::Mark('=');
        let (mut out, mut inside, mut rest) = (Self::default(), false, &tokens[..]);
        loop {
            match rest {
                [] => return (!inside).then_some(out),
                [Token::Mark('}'), after @ ..] if inside => (inside, rest) = (false, after),
                [
                    Token::Word(word),
                    Token::Quoted(name),
                    Token::Mark('='),
                    Token::Mark('{'),
                    after @ ..,
                ] if !inside && word == "オブジェクト" => {
                    out.objects.push(Fields {
                        name: name.clone(),
                        fields: Vec::new(),
                    });
                    (inside, rest) = (true, after);
                }
                [Token::Word(key), sign, after @ ..] if *sign == equals => {
                    // The values end where the next key or the end of the object comes.
                    let (mut depth, mut end) = (0, 0);
                    while let Some(token) = after.get(end) {
                        let next =
                            matches!(token, Token::Word(_)) && after.get(end + 1) == Some(&equals);
                        let object = matches!(token, Token::Word(_))
                            && matches!(after.get(end + 1), Some(Token::Quoted(_)));
                        match token {
                            _ if depth == 0 && (next || object) => break,
                            Token::Mark('{') => depth += 1,
                            Token::Mark('}') if depth == 0 => break,
                            Token::Mark('}') => depth -= 1,
                            _ => {}
                        }
                        end += 1;
                    }
                    let fields = if inside {
                        &mut out.objects.last_mut()?.fields
                    } else {
                        &mut out.outside.fields
                    };
                    fields.push((key.clone(), after[..end].to_vec()));
                    rest = &after[end..];
                }
                _ => return None,
            }
        }
    }
}
impl Fields {
    pub(super) fn get(&self, key: &str) -> &Values {
        self.fields
            .iter()
            .rfind(|f| f.0 == key)
            .map_or(&[], |f| &f.1)
    }
    pub(super) fn numbers(&self, key: &str) -> Vec<f32> {
        numbers(self.get(key))
    }
    pub(super) fn number(&self, key: &str, other: f32) -> f32 {
        self.numbers(key).first().copied().unwrap_or(other)
    }
    /// The first two numbers; one alone counts for both where `both` says so.
    pub(super) fn pair(&self, key: &str, both: bool) -> [f32; 2] {
        let n = self.numbers(key);
        let first = n.first().copied().unwrap_or(0.);
        [
            first,
            n.get(1).copied().unwrap_or(if both { first } else { 0. }),
        ]
    }
    pub(super) fn word(&self, key: &str) -> &str {
        match self.get(key).first() {
            Some(Token::Word(word) | Token::Quoted(word)) => word,
            _ => "",
        }
    }
    /// The place of a word in a list; a word that is not in it gives the first.
    pub(super) fn choice(&self, key: &str, choices: &[&str], other: usize) -> usize {
        let word = self.word(key);
        if word.is_empty() {
            return other;
        }
        choices.iter().position(|c| *c == word).unwrap_or_else(|| {
            log::warn!("System4 effect {}: {key} = {word} is not known", self.name);
            other
        })
    }
    pub(super) fn quoted(&self, key: &str) -> Vec<String> {
        let texts = self.get(key).iter().filter_map(|t| {
            if let Token::Quoted(t) = t {
                Some(t)
            } else {
                None
            }
        });
        texts.filter(|t| !t.is_empty()).cloned().collect()
    }
    /// The groups in braces: their numbers and their word.
    pub(super) fn groups(&self, key: &str) -> Vec<(Vec<f32>, &str)> {
        self.get(key)
            .split(|t| *t == Token::Mark('{'))
            .skip(1)
            .map(|group| {
                let word = group.iter().find_map(|t| match t {
                    Token::Word(w) if t.number().is_none() => Some(w.as_str()),
                    _ => None,
                });
                (numbers(group), word.unwrap_or(""))
            })
            .collect()
    }
}
pub(super) fn numbers(values: &Values) -> Vec<f32> {
    values.iter().filter_map(Token::number).collect()
}

/// Numbers by chance that are the same for the same seed.
#[derive(Clone, Copy, Debug)]
pub(super) struct Chance(pub(super) u32);
impl Chance {
    /// From 0 to below 1.
    pub(super) fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9);
        let z = (self.0 ^ (self.0 >> 16)).wrapping_mul(0x85eb_ca6b);
        let z = (z ^ (z >> 13)).wrapping_mul(0xc2b2_ae35);
        ((z ^ (z >> 16)) >> 8) as f32 / 16_777_216.
    }
    /// From -1 to 1.
    pub(super) fn around(&mut self) -> f32 {
        self.next() * 2. - 1.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_have_fields_with_lists() {
        let text = "ループ開始フレーム = 3 // start\nオブジェクト \"a\" = {\n種類 = ビルボード\nサイズ2 = 1.5, 2 ,\n -3\n\
            位置リスト = { 0, 1, 2, 3, 線形 }, { 9, 4, 5, 6, なし, 7, 8 }\nテクスチャ = \"\", \"x\"\n}\nオブジェクト \"b\" = { }";
        let script = Script::parse(text).unwrap();
        assert_eq!(script.outside.number("ループ開始フレーム", 0.), 3.);
        let [a, b] = &script.objects[..] else {
            panic!()
        };
        assert_eq!(
            (a.name.as_str(), a.word("種類"), a.numbers("サイズ2")),
            ("a", "ビルボード", vec![1.5, 2., -3.])
        );
        assert_eq!(
            a.groups("位置リスト")[1],
            (vec![9., 4., 5., 6., 7., 8.], "なし")
        );
        assert_eq!(
            (a.quoted("テクスチャ"), b.fields.len()),
            (vec!["x".to_owned()], 0)
        );
        assert!(Script::parse("オブジェクト \"a\" = { x = 1").is_none());
    }
}
