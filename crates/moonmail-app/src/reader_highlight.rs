//! Mark search terms in an already sanitized reader fragment. Matching is a
//! case-insensitive substring match of each query word, which approximates but
//! does not reproduce the FTS5 tokenizer. Only text nodes change; no markup from
//! the terms is ever parsed.
use {
    kuchikiki::{NodeRef, traits::TendrilSink as _},
    moonmail_core::{MailPredicate, TextField},
};

const MAX_FRAGMENT: usize = 2 * 1024 * 1024;
const MAX_MARKS: usize = 500;

/// Words from positive body/any-field text terms, longest first.
pub fn terms(predicate: &MailPredicate) -> Vec<String> {
    fn collect(predicate: &MailPredicate, out: &mut Vec<String>) {
        match predicate {
            MailPredicate::Text(term) if matches!(term.field, TextField::Any | TextField::Body) => {
                for word in term.value.split_whitespace() {
                    let word = word
                        .trim_matches(|ch: char| !ch.is_alphanumeric())
                        .to_lowercase();
                    if word.chars().count() >= 2 && !out.contains(&word) && out.len() < 16 {
                        out.push(word);
                    }
                }
            },
            MailPredicate::All(items) | MailPredicate::Any(items) => {
                for item in items {
                    collect(item, out);
                }
            },
            _ => {},
        }
    }
    let mut out = Vec::new();
    collect(predicate, &mut out);
    out.sort_by_key(|word| std::cmp::Reverse(word.len()));
    out
}

/// Byte ranges of matches in `text`, non-overlapping, in order.
fn matches(text: &str, terms: &[String]) -> Vec<(usize, usize)> {
    // Build a lowercase string alongside each lowered byte's original UTF-8
    // character bounds in `text` so case-folding expansions/contractions (e.g.
    // `İ` -> `i\u{307}`, `K` -> `k`) never produce invalid slice boundaries.
    let mut lower = String::with_capacity(text.len());
    let mut map: Vec<(usize, usize)> = Vec::with_capacity(text.len());
    for (byte_start, ch) in text.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        let before = lower.len();
        for lowered in ch.to_lowercase() {
            lower.push(lowered);
        }
        let added = lower.len() - before;
        map.resize(map.len() + added, (byte_start, byte_end));
    }
    let mut found: Vec<(usize, usize)> = Vec::new();
    for term in terms {
        if term.is_empty() {
            continue;
        }
        let mut from = 0;
        while let Some(offset) = lower[from..].find(term.as_str()) {
            let l_start = from + offset;
            let l_end = l_start + term.len();
            if let (Some(&(orig_start, _)), Some(&(_, orig_end))) =
                (map.get(l_start), map.get(l_end - 1))
                && orig_start < orig_end
                && text.is_char_boundary(orig_start)
                && text.is_char_boundary(orig_end)
                && !found.iter().any(|(a, b)| orig_start < *b && *a < orig_end)
            {
                found.push((orig_start, orig_end));
            }
            from = l_end;
        }
    }
    found.sort_unstable();
    found
}

/// A detached empty `<mark>` element, built by the parser so no markup
/// crate types are needed here.
fn mark_element() -> Option<NodeRef> {
    let template = kuchikiki::parse_html().one("<mark></mark>").document_node;
    let mark = template.select_first("mark").ok()?.as_node().clone();
    mark.detach();
    Some(mark)
}

/// Wrap matches in `<mark>`. Returns the input unchanged when nothing matches
/// or the fragment is too large to rewrite on the selection path.
pub fn highlight(fragment: &str, terms: &[String]) -> String {
    if terms.is_empty() || fragment.len() > MAX_FRAGMENT {
        return fragment.to_owned();
    }
    let document = kuchikiki::parse_html().one(fragment).document_node;
    let mut texts = Vec::new();
    for node in document.descendants() {
        if node.as_text().is_some()
            && !node.ancestors().any(|parent| {
                parent.as_element().is_some_and(|element| {
                    matches!(
                        element.name.local.as_ref(),
                        "style" | "script" | "title" | "head"
                    )
                })
            })
        {
            texts.push(node);
        }
    }
    let mut marks = 0;
    for node in texts {
        if marks >= MAX_MARKS {
            break;
        }
        let Some(text) = node.as_text().map(|text| text.borrow().to_string()) else {
            continue;
        };
        let ranges = matches(&text, terms);
        if ranges.is_empty() {
            continue;
        }
        let mut last = 0;
        for (start, end) in ranges {
            if marks >= MAX_MARKS {
                break;
            }
            if start > last {
                node.insert_before(NodeRef::new_text(&text[last..start]));
            }
            let Some(mark) = mark_element() else {
                return fragment.to_owned();
            };
            mark.append(NodeRef::new_text(&text[start..end]));
            node.insert_before(mark);
            last = end;
            marks += 1;
        }
        if last < text.len() {
            node.insert_before(NodeRef::new_text(&text[last..]));
        }
        node.detach();
    }
    if marks == 0 {
        return fragment.to_owned();
    }
    let Ok(body) = document.select_first("body") else {
        return fragment.to_owned();
    };
    body.as_node()
        .children()
        .map(|child| child.to_string())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_only_text_and_never_parses_term_markup() -> anyhow::Result<()> {
        let predicate = moonmail_search::parse_query(
            "Invoice body:\"due date\" subject:ignored NOT other <b>",
        )?;
        let words = terms(&predicate);
        assert!(words.contains(&"invoice".to_owned()) && words.contains(&"due".to_owned()));
        assert!(!words.contains(&"ignored".to_owned()));
        let html = highlight(
            r#"<p title="invoice">Your INVOICE is <a>due</a> soon.</p><style>.invoice{}</style><pre>&lt;b&gt;</pre>"#,
            &words,
        );
        assert!(html.contains("<mark>INVOICE</mark>"));
        assert!(html.contains("<a><mark>due</mark></a>"));
        assert!(html.contains(r#"title="invoice""#));
        assert!(html.contains(".invoice{}"));
        assert!(!html.contains("<b>"));
        assert_eq!(highlight("<p>nothing</p>", &words), "<p>nothing</p>");
        Ok(())
    }

    #[test]
    fn unicode_case_folding_length_shifts_never_panic() {
        // `İ` expands 2->3 bytes and `K` shrinks 3->1 bytes: equal total length
        // (10 bytes), shifted char boundaries. Must highlight without panicking.
        let html = highlight("<p>İİfooK</p>", &["foo".to_owned()]);
        assert_eq!(html, "<p>İİ<mark>foo</mark>K</p>");
    }
}
