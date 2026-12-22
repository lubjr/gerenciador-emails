//! The plain text and the links of a body, read with html5ever's tokenizer.
//!
//! Scripts, styles, templates, the title and comments are left out, because
//! the person never sees them: text hidden there must not reach the AI or
//! the rules. So is what an inline style or the `hidden` attribute hides,
//! and text in the colour of its background, set inline or by `bgcolor`
//! (see [`super::style`]). A page with a style sheet has no known default
//! background, so there only an inline background can hide text by colour.

use std::cell::RefCell;

use html5ever::tendril::StrTendril;
use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer,
};

use super::Link;
use super::style::{self, Color};

/// Elements whose text is never shown.
const HIDDEN: &[&str] = &["script", "style", "template", "title", "noframes"];

/// Elements that never have an end tag.
const VOID: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source",
    "track", "wbr",
];

/// Elements whose `bgcolor` attribute sets their background.
const BGCOLOR: &[&str] = &["body", "table", "tr", "td", "th", "div"];

/// Elements that end an open one of the same name when they start.
const SELF_ENDING: &[&str] = &["p", "li", "tr", "td", "th", "option", "dt", "dd"];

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
    // With a style sheet, the page's background may be anything, so text
    // colour hides nothing unless the background is set inline.
    let sink = Sink::default();
    sink.reader.borrow_mut().page =
        (!html.to_ascii_lowercase().contains("<style")).then_some(style::PAGE);
    let tokenizer = Tokenizer::new(sink, Default::default());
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
    /// Open script, style and the like.
    hidden: u32,
    /// The open elements, outermost first, with what their style says.
    elements: Vec<(String, style::Style)>,
    /// The page's background when nothing inline sets one, if known.
    page: Option<Color>,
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
        }
        match tag.kind {
            TagKind::StartTag => self.start(tag, name),
            TagKind::EndTag => self.end(name),
        }
        TokenSinkResult::Continue
    }

    fn start(&mut self, tag: &Tag, name: &str) {
        let attribute = |wanted: &str| {
            tag.attrs
                .iter()
                .find(|attr| &*attr.name.local == wanted)
                .map(|attr| attr.value.trim().to_owned())
        };
        if SELF_ENDING.contains(&name) && self.elements.last().is_some_and(|(open, _)| open == name)
        {
            self.elements.pop();
        }
        let (style_value, bgcolor, font_color) = (
            attribute("style"),
            attribute("bgcolor").filter(|_| BGCOLOR.contains(&name)),
            attribute("color").filter(|_| name == "font"),
        );
        let found = style::read(style::Attributes {
            style: style_value.as_deref(),
            hidden: attribute("hidden").is_some(),
            bgcolor: bgcolor.as_deref(),
            font_color: font_color.as_deref(),
        });
        if !tag.self_closing && !VOID.contains(&name) {
            self.elements.push((name.to_owned(), found));
        }
        if name == "a" && !tag.self_closing && self.visible() {
            self.open = attribute("href").map(|href| (href, String::new()));
        }
    }

    fn end(&mut self, name: &str) {
        if let Some(at) = self.elements.iter().rposition(|(open, _)| open == name) {
            self.elements.truncate(at);
        }
    }

    /// Whether text here can be seen: no open element hides it and its
    /// colour is not its background's.
    fn visible(&self) -> bool {
        if self.hidden > 0 || self.elements.iter().any(|(_, found)| found.hides) {
            return false;
        }
        let color = self
            .elements
            .iter()
            .rev()
            .find_map(|(_, found)| found.color)
            .unwrap_or(style::TEXT);
        let background = self
            .elements
            .iter()
            .rev()
            .find_map(|(_, found)| found.background)
            .or(self.page);
        !style::invisible(color, background)
    }

    fn characters(&mut self, text: &str) {
        if !self.visible() {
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
