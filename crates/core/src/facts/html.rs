//! The plain text and the links of a body, read with html5ever's tokenizer.
//!
//! Scripts, styles, templates, the title and comments are left out, because
//! the person never sees them: text hidden there must not reach the AI or
//! the rules.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};

use super::Link;

/// Elements whose text is never shown.
const HIDDEN: &[&str] = &["script", "style", "template", "title", "noframes"];

/// Elements that start a new line.
const BLOCKS: &[&str] = &[
    "p",
    "br",
    "div",
    "li",
    "tr",
    "td",
    "th",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "table",
    "ul",
    "ol",
    "blockquote",
    "hr",
    "section",
    "article",
    "header",
    "footer",
    "pre",
];

/// The text and the links of an HTML body.
pub fn read(html: &str) -> (String, Vec<Link>) {
    let input = BufferQueue::default();
    input.push_back(StrTendril::from_slice(html));
    let tokenizer = Tokenizer::new(Sink::default(), Default::default());
    let _ = tokenizer.feed(&input);
    tokenizer.end();
    let reader = tokenizer.sink.reader.into_inner();
    (tidy(&reader.text), reader.links)
}

/// The text and the links of a plain text body: every `http` or `https`
/// address it shows, with the address as its own text.
pub fn read_text(text: &str) -> (String, Vec<Link>) {
    let links = text
        .split_whitespace()
        .map(|word| word.trim_matches(|c: char| "<>()[]{}\"'.,;!".contains(c)))
        .filter(|word| {
            let lower = word.to_ascii_lowercase();
            lower.starts_with("http://") || lower.starts_with("https://")
        })
        .map(|word| Link::new(word, word))
        .collect();
    (tidy(text), links)
}

#[derive(Default)]
struct Sink {
    reader: RefCell<Reader>,
}

#[derive(Default)]
struct Reader {
    text: String,
    links: Vec<Link>,
    /// The link being read: its target and the text so far.
    open: Option<(String, String)>,
    hidden: u32,
}

impl Reader {
    fn tag(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name: &str = &tag.name;
        if HIDDEN.contains(&name) {
            match tag.kind {
                TagKind::StartTag if !tag.self_closing => {
                    self.hidden += 1;
                    return match name {
                        "script" => TokenSinkResult::RawData(RawKind::ScriptData),
                        "style" | "noframes" => TokenSinkResult::RawData(RawKind::Rawtext),
                        "title" => TokenSinkResult::RawData(RawKind::Rcdata),
                        _ => TokenSinkResult::Continue,
                    };
                }
                TagKind::EndTag => self.hidden = self.hidden.saturating_sub(1),
                TagKind::StartTag => {}
            }
            return TokenSinkResult::Continue;
        }
        if BLOCKS.contains(&name) {
            self.text.push('\n');
        }
        if name == "a" {
            self.close_link();
            if tag.kind == TagKind::StartTag && !tag.self_closing {
                let href = tag
                    .attrs
                    .iter()
                    .find(|attr| &*attr.name.local == "href")
                    .map(|attr| attr.value.trim().to_owned());
                self.open = href.map(|href| (href, String::new()));
            }
        }
        TokenSinkResult::Continue
    }

    fn characters(&mut self, text: &str) {
        if self.hidden > 0 {
            return;
        }
        self.text.push_str(text);
        if let Some((_, shown)) = &mut self.open {
            shown.push_str(text);
        }
    }

    fn close_link(&mut self) {
        if let Some((target, shown)) = self.open.take() {
            let shown = shown.split_whitespace().collect::<Vec<_>>().join(" ");
            self.links.push(Link::new(&shown, &target));
        }
    }
}

impl TokenSink for Sink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        let mut reader = self.reader.borrow_mut();
        match token {
            Token::TagToken(tag) => return reader.tag(&tag),
            Token::CharacterTokens(text) => reader.characters(&text),
            Token::EOFToken => reader.close_link(),
            Token::CommentToken(_)
            | Token::DoctypeToken(_)
            | Token::NullCharacterToken
            | Token::ParseError(_) => {}
        }
        TokenSinkResult::Continue
    }
}

/// One space between words and no blank lines.
fn tidy(text: &str) -> String {
    text.lines()
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
