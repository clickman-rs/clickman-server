//! One preparation path for test sends, new versions and legacy deliveries.
use super::{FieldOutput, MAX_RENDERED_BYTES, invalid};
use clickman_storage::Result;
use regex::Regex;
use scraper::{Html, Selector};
use std::sync::LazyLock;

const PROPERTIES: &[&str] = &[
    "background",
    "background-color",
    "color",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-weight",
    "line-height",
    "letter-spacing",
    "text-align",
    "text-decoration",
    "text-transform",
    "white-space",
    "word-break",
    "overflow-wrap",
    "vertical-align",
    "display",
    "box-sizing",
    "width",
    "height",
    "max-height",
    "min-height",
    "max-width",
    "min-width",
    "margin",
    "margin-left",
    "margin-right",
    "margin-top",
    "margin-bottom",
    "padding",
    "padding-left",
    "padding-right",
    "padding-top",
    "padding-bottom",
    "border",
    "border-collapse",
    "border-radius",
    "border-width",
    "border-style",
    "border-color",
    "border-bottom",
    "border-top",
    "border-left",
    "border-right",
    "border-spacing",
    "list-style-type",
    "opacity",
    "direction",
    "float",
    "clear",
    "overflow",
    "align-items",
    "justify-content",
    "gap",
    "flex",
    "flex-direction",
    "flex-wrap",
];

// Ammonia filters inline declarations, not stylesheets. Only re-emit responsive
// rules with simple selectors, primitive values and allowed properties. No
// imports, arbitrary CSS functions, escapes, nested rules or markup.
fn responsive_css(css: &str) -> String {
    static MEDIA: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?i)@media\s+([a-z0-9():.,\s-]+)\s*\{((?:\s*[a-z0-9.*#_,:\s-]+\{[^{}]*\})+\s*)\}",
        )
        .unwrap()
    });
    static RULE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)([a-z0-9.*#_,:\s-]+)\{([^{}]*)\}").unwrap());
    static VALUE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[a-z0-9 .,%#_-]+(?:!\s*important)?$").unwrap());
    let mut output = String::new();
    for media in MEDIA.captures_iter(css) {
        let mut rules = String::new();
        for rule in RULE.captures_iter(&media[2]) {
            let mut declarations = String::new();
            for pair in rule[2].split(';') {
                let Some((name, value)) = pair.split_once(':') else {
                    continue;
                };
                let (name, value) = (name.trim(), value.trim());
                if PROPERTIES.contains(&name) && VALUE.is_match(value) {
                    declarations.push_str(&format!("{name}:{value};"));
                }
            }
            if !declarations.is_empty() {
                rules.push_str(&format!("{}{{{declarations}}}", rule[1].trim()));
            }
        }
        if !rules.is_empty() {
            output.push_str(&format!("@media {}{{{rules}}}", media[1].trim()));
        }
    }
    output
}

pub(super) fn compile(source: &str, email: bool) -> Result<String> {
    // Bound CSS expansion as well as the original Liquid output. The crate
    // is built without either of its network and file loaders.
    let mut out = FieldOutput::default();
    css_inline::CSSInliner::options()
        .load_remote_stylesheets(false)
        .keep_at_rules(email)
        .build()
        .inline_to(source, &mut out)
        .map_err(|_| invalid("cannot inline HTML or output exceeds 128 KiB"))?;
    let inlined = String::from_utf8(out.bytes).map_err(invalid)?;
    let doc = Html::parse_document(&inlined);
    static BODY: LazyLock<Selector> = LazyLock::new(|| Selector::parse("body").unwrap());
    static STYLE: LazyLock<Selector> = LazyLock::new(|| Selector::parse("style").unwrap());
    let body = doc
        .select(&BODY)
        .next()
        .ok_or_else(|| invalid("invalid HTML body"))?;
    let mut cleaner = ammonia::Builder::default();
    cleaner
        .url_relative(ammonia::UrlRelative::Deny)
        .url_schemes(["https", "http", "mailto", "tel"].into())
        .add_generic_attributes(["class", "style", "dir"])
        .add_tag_attributes(
            "table",
            [
                "width",
                "height",
                "cellpadding",
                "cellspacing",
                "border",
                "role",
            ],
        )
        .add_tag_attributes("td", ["width", "height", "valign"])
        .filter_style_properties(PROPERTIES.iter().copied().collect());
    if !email {
        cleaner.rm_tags(["img"]);
    }
    let mut content = body.inner_html();
    // The native renderer consumes a fragment. Preserve an author's explicit
    // body styles on a container without introducing default margins.
    if let Some(style) = body.attr("style") {
        let escaped = ammonia::clean_text(style);
        content = format!(r#"<div style="{escaped}">{content}</div>"#);
    }
    let mut result = cleaner.clean(&content).to_string();
    if email && !result.trim().is_empty() {
        let css: String = doc
            .select(&STYLE)
            .flat_map(|s| s.text())
            .map(responsive_css)
            .collect();
        if !css.is_empty() {
            result = format!("<html><head><style>{css}</style></head><body>{result}</body></html>");
        }
    }
    if result.len() > MAX_RENDERED_BYTES {
        return Err(invalid("prepared HTML exceeds 128 KiB"));
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inlines_without_loading_resources_or_retaining_active_markup() {
        let input = r#"<link rel="stylesheet" href="file:///unavailable"><style>p {color: red}</style>
            <script>never()</script><p onclick="never()"><a href="javascript:never()">Welcome</a></p>"#;
        for email in [false, true] {
            let result = compile(input, email).unwrap();
            assert!(
                result.contains("red") && result.contains("Welcome"),
                "{result}"
            );
            for token in [
                "never",
                "<script",
                "<link",
                "onclick",
                "javascript:",
                "file:",
            ] {
                assert!(!result.contains(token), "{result}");
            }
        }
    }

    #[test]
    fn media_is_email_only_and_cannot_introduce_network_requests() {
        let input = r#"<style>@media (max-width: 640px) { .hero {width: 100% !important; background: url(https://invalid.test); } }</style><div class="hero">Hello</div>"#;
        let mail = compile(input, true).unwrap();
        assert!(mail.contains("@media") && mail.contains("100%"), "{mail}");
        assert!(!mail.contains("invalid.test"));
        assert!(!compile(input, false).unwrap().contains("@media"));
    }

    #[test]
    fn retains_explicit_body_styles_without_adding_a_background() {
        assert_eq!(compile("<b>X</b>", false).unwrap(), "<b>X</b>");
        let html = compile(
            "<body style='background-color: pink; padding: 4px'>A</body>",
            false,
        )
        .unwrap();
        assert!(html.contains("pink") && html.contains("4px"), "{html}");
    }
}
