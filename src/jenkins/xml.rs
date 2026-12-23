//! Jenkins' `config.xml`, read safely. A hostile or compromised Jenkins can send anything, so
//! this is the only door to the XML: no DTD (so no entities of its own, no external entities,
//! no billion laughs), size, node and depth limits, and plain UTF-8 text.

use roxmltree::{Document, Node, ParsingOptions};

/// A bigger `config.xml` is not analysed. Real ones are a few kilobytes.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_NODES: u32 = 100_000;
const MAX_DEPTH: usize = 64;

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    TooLarge,
    NotUtf8,
    /// A `<!DOCTYPE`: where entities and external references would come from.
    Dtd,
    TooDeep,
    /// The reader's own message, one line.
    Broken(String),
}

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refused::TooLarge => write!(f, "the file is larger than {} MiB", MAX_BYTES >> 20),
            Refused::NotUtf8 => f.write_str("the file is not UTF-8"),
            Refused::Dtd => f.write_str("the file has a DOCTYPE, which is never read"),
            Refused::TooDeep => write!(f, "elements are nested more than {MAX_DEPTH} deep"),
            Refused::Broken(why) => write!(f, "not well-formed XML: {why}"),
        }
    }
}

pub fn text(bytes: &[u8]) -> Result<&str, Refused> {
    if bytes.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    std::str::from_utf8(bytes).map_err(|_| Refused::NotUtf8)
}

pub fn parse(text: &str) -> Result<Document<'_>, Refused> {
    if text.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    // No DTD, and no resolver for external entities: both are the defaults, said again.
    let options = ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_NODES,
        entity_resolver: None,
    };
    let document = Document::parse_with_options(text, options).map_err(|e| match e {
        roxmltree::Error::DtdDetected => Refused::Dtd,
        other => Refused::Broken(
            other
                .to_string()
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(200)
                .collect(),
        ),
    })?;
    // Parents come before their children, so one pass gives every node its depth.
    let mut depths = vec![0usize; document.descendants().count() + 1];
    for node in document.descendants().filter(Node::is_element) {
        let parent = node.parent().map_or(0, |p| depths[p.id().get_usize()]);
        let depth = parent + 1;
        if depth > MAX_DEPTH {
            return Err(Refused::TooDeep);
        }
        depths[node.id().get_usize()] = depth;
    }
    Ok(document)
}

/// The first child element called `name`.
pub fn child<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    node.children()
        .find(|c| c.is_element() && c.tag_name().name() == name)
}

/// The text inside the child `name`, trimmed. `None` if there is no such child.
pub fn text_of<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name).map(|c| c.text().unwrap_or("").trim())
}

/// The text inside the child `name`, exactly as written.
pub fn raw_of<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    child(node, name).map(|c| c.text().unwrap_or(""))
}

pub fn flag(node: Node<'_, '_>, name: &str) -> bool {
    text_of(node, name) == Some("true")
}

/// `plugin="git@5.2.0"` gives `git`.
pub fn plugin_id<'a>(node: Node<'a, '_>) -> Option<&'a str> {
    let value = node.attribute("plugin")?;
    let id = value.split('@').next()?;
    (!id.is_empty()).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_ordinary_file_with_xml_1_1() {
        let text = "<?xml version='1.1' encoding='UTF-8'?><project><a>x &amp; y</a></project>";
        let doc = parse(text).map_err(|e| e.to_string());
        let doc = doc.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(text_of(doc.root_element(), "a"), Some("x & y"));
    }

    #[test]
    fn a_doctype_is_refused_before_anything_is_expanded() {
        let laughs = "<?xml version=\"1.0\"?><!DOCTYPE l [<!ENTITY a \"aaaaaaaaaa\">\
            <!ENTITY b \"&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;\"><!ENTITY c \"&b;&b;&b;&b;&b;&b;&b;&b;\">]>\
            <project>&c;</project>";
        assert_eq!(parse(laughs).err(), Some(Refused::Dtd));
        let xxe = "<?xml version=\"1.0\"?><!DOCTYPE p [<!ENTITY x SYSTEM \"file:///etc/passwd\">]>\
            <project><a>&x;</a></project>";
        assert_eq!(parse(xxe).err(), Some(Refused::Dtd));
        let external = "<!DOCTYPE p SYSTEM \"http://127.0.0.1:1/evil.dtd\"><project/>";
        assert_eq!(parse(external).err(), Some(Refused::Dtd));
        // No DOCTYPE, so no entity of its own: an undefined one is an error, not a lookup.
        assert!(matches!(
            parse("<project>&x;</project>"),
            Err(Refused::Broken(_))
        ));
        // Predefined and numeric references are all there is.
        let ok = parse("<p>&lt;&#65;&#x42;</p>");
        assert_eq!(
            ok.map(|d| d.root_element().text().map(str::to_owned)).ok(),
            Some(Some("<AB".into()))
        );
    }

    #[test]
    fn limits_hold() {
        let deep = format!("{}{}", "<a>".repeat(200), "</a>".repeat(200));
        assert_eq!(parse(&deep).err(), Some(Refused::TooDeep));
        let very_deep = format!("{}{}", "<a>".repeat(200_000), "</a>".repeat(200_000));
        assert!(parse(&very_deep).is_err());
        let wide = format!("<r>{}</r>", "<a/>".repeat(200_000));
        assert!(matches!(parse(&wide), Err(Refused::Broken(_))));
        let big = vec![b'a'; MAX_BYTES + 1];
        assert_eq!(text(&big), Err(Refused::TooLarge));
        assert_eq!(text(&[0xff, 0xfe]), Err(Refused::NotUtf8));
        assert!(matches!(parse("<a><b></a>"), Err(Refused::Broken(_))));
        assert!(matches!(parse(""), Err(Refused::Broken(_))));
    }

    #[test]
    fn plugin_attribute() {
        let doc = parse("<a plugin=\"git@5.2\"/>").map_err(|e| e.to_string());
        let doc = doc.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(plugin_id(doc.root_element()), Some("git"));
    }
}
