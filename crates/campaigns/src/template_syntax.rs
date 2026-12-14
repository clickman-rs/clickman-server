use crate::campaigns::invalid;
use clickman_storage::Result;
use liquid_core::{
    BlockReflection, Expression, Language, ParseBlock, Renderable, Runtime, TagBlock, TagTokenIter,
    parser::BlockElement,
};
use std::{io::Write, sync::OnceLock};

/// Walk Liquid's parsed tokens, including outputs in inactive branches. The
/// normal template parser still owns block nesting, operators and rendering.
#[derive(Clone, Copy)]
enum Scan {
    EscapeHtml,
    CheckVariables,
}

impl BlockReflection for Scan {
    fn start_tag(&self) -> &str {
        "clickman_inspect"
    }
    fn end_tag(&self) -> &str {
        "endclickman_inspect"
    }
    fn description(&self) -> &str {
        "Visit template expressions"
    }
}

#[derive(Debug)]
struct EscapedSource(String);
impl Renderable for EscapedSource {
    fn render_to(&self, out: &mut dyn Write, _: &dyn Runtime) -> liquid_core::Result<()> {
        out.write_all(self.0.as_bytes())
            .map_err(|e| liquid_core::Error::with_msg(e.to_string()))
    }
}

#[derive(Debug)]
struct Operands(Vec<Expression>);
impl Renderable for Operands {
    fn render_to(&self, _: &mut dyn Write, runtime: &dyn Runtime) -> liquid_core::Result<()> {
        for value in &self.0 {
            value.evaluate(runtime)?;
        }
        Ok(())
    }
}

impl ParseBlock for Scan {
    fn reflection(&self) -> &dyn BlockReflection {
        self
    }
    fn parse(
        &self,
        _: TagTokenIter<'_>,
        mut block: TagBlock<'_, '_>,
        language: &Language,
    ) -> liquid_core::Result<Box<dyn Renderable>> {
        let mut escaped = String::new();
        let mut checks = Vec::<Box<dyn Renderable>>::new();
        while let Some(el) = block.next()? {
            match (self, el) {
                (_, BlockElement::Invalid(el)) => {
                    el.parse(&mut block)?;
                }
                (Self::EscapeHtml, BlockElement::Expression(el)) => {
                    let token = el.as_str();
                    let closing = token
                        .rfind("}}")
                        .expect("Liquid output has a closing delimiter");
                    let split = closing - usize::from(token[..closing].ends_with('-'));
                    escaped.push_str(&token[..split]);
                    if !token[..split]
                        .rsplit_once('|')
                        .is_some_and(|(_, filter)| filter.trim() == "escape")
                    {
                        escaped.push_str(" | escape ");
                    }
                    escaped.push_str(&token[split..]);
                }
                (Self::EscapeHtml, el) => escaped.push_str(el.as_str()),
                (Self::CheckVariables, BlockElement::Expression(el)) => {
                    checks.push(el.parse(language)?)
                }
                (Self::CheckVariables, BlockElement::Tag(tag))
                    if matches!(tag.name(), "if" | "elsif" | "unless") =>
                {
                    // Liquid condition terms alternate value, operator, value.
                    // Its parser resolves quoted literals, nested and dynamic indexes.
                    let values = tag
                        .into_tokens()
                        .step_by(2)
                        .map(|t| t.expect_value().into_result())
                        .collect::<liquid_core::Result<Vec<_>>>()?;
                    checks.push(Box::new(Operands(values)));
                }
                (Self::CheckVariables, _) => {}
            }
        }
        Ok(match self {
            Self::EscapeHtml => Box::new(EscapedSource(escaped)),
            Self::CheckVariables => Box::new(liquid_core::runtime::Template::new(checks)),
        })
    }
}

impl Scan {
    fn parse(self, source: &str) -> Result<liquid::Template> {
        static ESCAPE: OnceLock<liquid::Parser> = OnceLock::new();
        static CHECK: OnceLock<liquid::Parser> = OnceLock::new();
        let parser = match self {
            Self::EscapeHtml => &ESCAPE,
            Self::CheckVariables => &CHECK,
        }
        .get_or_init(|| {
            liquid::ParserBuilder::new()
                .block(self)
                .filter(liquid_lib::stdlib::Escape)
                .build()
                .expect("built-in template inspection language")
        });
        let document = format!("{{% clickman_inspect %}}{source}{{% endclickman_inspect %}}");
        parser.parse(&document).map_err(invalid)
    }
}

pub(crate) fn escaped_outputs(source: &str) -> Result<String> {
    Scan::EscapeHtml
        .parse(source)?
        .render(&liquid::Object::new())
        .map_err(invalid)
}

pub(crate) fn uses_liquid(source: &str) -> bool {
    source.contains("{{") || source.contains("{%")
}

pub(crate) fn check_variables(source: &str, globals: &liquid::Object) -> Result<()> {
    if uses_liquid(source) {
        Scan::CheckVariables
            .parse(source)?
            .render_to(&mut std::io::sink(), globals)
            .map_err(invalid)?;
    }
    Ok(())
}
