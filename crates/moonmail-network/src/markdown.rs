//! Opt-in Markdown composition, as MailMate sends it: the text/plain part is
//! exactly what was typed, and a text/html alternative is rendered from it.

use crate::{Error, Result};

/// The HTML alternative for `text`, read as GitHub-flavored Markdown
/// (CommonMark: a single line break joins lines; a blank line or two
/// trailing spaces breaks them). Raw HTML in the text is escaped, never
/// passed through, and only safe link protocols become links.
pub(crate) fn html_alternative(text: &str) -> Result<String> {
    let body = markdown::to_html_with_options(text, &markdown::Options::gfm())
        .map_err(|_| Error::Invalid("The Markdown could not be rendered"))?;
    Ok(format!(
        "<!DOCTYPE html>\n<html><head><meta charset=\"utf-8\"></head><body>\n{body}</body></html>\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_markdown_and_escapes_raw_html() -> Result<()> {
        let html = html_alternative(
            "# Plan\n\n- **one**\n- two\n\n> quoted\n\n<script>x()</script>\n[a](javascript:alert(1))",
        )?;
        assert!(html.contains("<h1>Plan</h1>"), "{html}");
        assert!(html.contains("<strong>one</strong>"), "{html}");
        assert!(html.contains("<blockquote>"), "{html}");
        assert!(!html.contains("<script>"), "{html}");
        assert!(!html.contains("javascript:"), "{html}");
        Ok(())
    }
}
