//! The encoding of a game's texts. The originals are in Shift-JIS; the Chinese
//! releases have the same formats and programs with texts in GBK.
use anyhow::{Context, Result, ensure};
#[cfg(feature = "native-text")]
use crysirror_text_legacy::{ByteNumberSymbols, ByteStringProfile};
use std::borrow::Cow;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CodePage {
    #[default]
    ShiftJis,
    Gbk,
}
impl CodePage {
    fn table(self) -> &'static encoding_rs::Encoding {
        match self {
            Self::ShiftJis => encoding_rs::SHIFT_JIS,
            Self::Gbk => encoding_rs::GBK,
        }
    }
    /// Whether a byte begins a character of two bytes.
    pub fn is_lead(self, byte: u8) -> bool {
        match self {
            Self::ShiftJis => matches!(byte, 0x81..=0x9f | 0xe0..=0xfc),
            Self::Gbk => (0x81..=0xfe).contains(&byte),
        }
    }
    /// A text with signs in place of what cannot be read.
    pub fn readable(self, bytes: &[u8]) -> Cow<'_, str> {
        self.table().decode_without_bom_handling(bytes).0
    }
    /// A text without errors.
    pub fn text(self, bytes: &[u8], most: usize) -> Result<String> {
        if self == Self::ShiftJis {
            return crysirror_resource::text_stream::decode_shift_jis(bytes, most);
        }
        ensure!(bytes.len() <= most, "GBK text byte limit");
        let text = self
            .table()
            .decode_without_bom_handling_and_without_replacement(bytes);
        Ok(text.context("invalid GBK text")?.into_owned())
    }
    /// `None` when the encoding does not have all characters of the text.
    pub fn encode(self, text: &str) -> Option<Vec<u8>> {
        let (bytes, _, errors) = self.table().encode(text);
        (!errors).then(|| bytes.into_owned())
    }
    /// How the string instructions tell characters apart.
    #[cfg(feature = "native-text")]
    pub(crate) fn bytes(self) -> ByteStringProfile {
        match self {
            Self::ShiftJis => ByteStringProfile::SHIFT_JIS_MASK,
            Self::Gbk => ByteStringProfile::GBK_RANGE,
        }
    }
    /// The same for the libraries, which go by the system's code page.
    #[cfg(feature = "native-text")]
    pub(crate) fn native_bytes(self) -> ByteStringProfile {
        match self {
            Self::ShiftJis => ByteStringProfile::SHIFT_JIS_CRT,
            Self::Gbk => ByteStringProfile::GBK_RANGE,
        }
    }
    #[cfg(feature = "native-text")]
    pub(crate) fn digits(self) -> ByteNumberSymbols {
        match self {
            Self::ShiftJis => ByteNumberSymbols::ShiftJis,
            Self::Gbk => ByteNumberSymbols::Gbk,
        }
    }
    /// Judges texts by rows of at least four characters that one encoding uses all
    /// the time: hiragana, or common Chinese characters. `None` without such rows.
    pub fn guess<'a>(texts: impl IntoIterator<Item = &'a [u8]>) -> Option<Self> {
        let count = |text: &[u8], fits: fn(&[u8]) -> bool| {
            let (mut at, mut total) = (0, 0);
            while at + 2 <= text.len() {
                let run = text[at..].chunks_exact(2).take_while(|c| fits(c)).count();
                total += if run >= 4 { run } else { 0 };
                at += (run * 2).max(1);
            }
            total
        };
        let (mut japanese, mut chinese) = (0, 0);
        for text in texts {
            japanese += count(text, |c| c[0] == 0x82 && (0x9f..=0xf1).contains(&c[1]));
            chinese += count(text, |c| (0xb0..=0xf7).contains(&c[0]) && c[1] >= 0xa1);
        }
        match japanese.cmp(&chinese) {
            std::cmp::Ordering::Greater => Some(Self::ShiftJis),
            std::cmp::Ordering::Less => Some(Self::Gbk),
            std::cmp::Ordering::Equal => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_game_is_read_in_its_own_encoding() {
        let gbk = CodePage::Gbk.encode("这是一个测试").unwrap();
        let sjis = CodePage::ShiftJis.encode("これはためしです").unwrap();
        assert_eq!(
            CodePage::guess([gbk.as_slice(), b"plain"]),
            Some(CodePage::Gbk)
        );
        assert_eq!(CodePage::guess([sjis.as_slice()]), Some(CodePage::ShiftJis));
        assert_eq!(CodePage::guess([&b"plain"[..]]), None);
        assert_eq!(CodePage::Gbk.text(&gbk, 100).unwrap(), "这是一个测试");
        assert!(CodePage::Gbk.text(&gbk[..3], 100).is_err());
        assert!(CodePage::ShiftJis.encode("这是").is_none());
        // Bytes that are small kana letters in the one begin characters in the other.
        assert!(CodePage::Gbk.is_lead(0xb0) && !CodePage::ShiftJis.is_lead(0xb0));
    }
}
