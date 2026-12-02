use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use scip::symbol::format_symbol;
use scip::types::descriptor::Suffix;
use scip::types::symbol_information::Kind;
use scip::types::{Descriptor, Package, Symbol, SymbolInformation, SyntaxKind};

use crate::glean::{AppType, Declaration};

#[derive(Debug, Default)]
pub struct SymbolOptions {
    pub application_versions: BTreeMap<String, String>,
    pub otp_version: Option<String>,
    pub unknown_application: Option<String>,
}

pub struct Symbols<'a> {
    pub options: &'a SymbolOptions,
    pub apps: &'a BTreeMap<String, AppType>,
}

fn descriptor(name: &str, suffix: Suffix) -> Descriptor {
    Descriptor {
        name: name.into(),
        suffix: suffix.into(),
        ..Default::default()
    }
}

fn method(name: &str, arity: u32) -> Descriptor {
    Descriptor {
        disambiguator: arity.to_string(),
        ..descriptor(name, Suffix::Method)
    }
}

fn validate_package_component(label: &str, value: &str) -> Result<()> {
    ensure!(
        !value.trim().is_empty(),
        "{label} must not be empty or whitespace"
    );
    ensure!(
        value == value.trim(),
        "{label} {value:?} must not have leading or trailing whitespace"
    );
    ensure!(
        value != ".",
        "{label} must not be '.' (reserved SCIP empty placeholder)"
    );
    ensure!(
        !value.chars().any(char::is_control),
        "{label} {value:?} must not contain control characters"
    );
    Ok(())
}

impl Symbols<'_> {
    pub fn application<'a>(&'a self, app: &'a str) -> Result<&'a str> {
        ensure!(
            !app.trim().is_empty(),
            "ELP emitted an empty application name"
        );
        let resolved = if app == "unknown" {
            self.options.unknown_application.as_deref().context(
                "ELP could not identify an owning application; configure the ELP project \
                 or supply --application-name to name otherwise unknown applications",
            )?
        } else {
            app
        };
        validate_package_component("application name", resolved)?;
        Ok(resolved)
    }

    pub fn information(&self, declaration: &Declaration) -> Result<SymbolInformation> {
        let name = declaration.name();
        ensure!(!name.is_empty(), "ELP emitted an empty declaration name");
        let app = self.application(declaration.app())?;
        let mut descriptors = Vec::new();
        let mut namespace = |module: &str| -> Result<()> {
            ensure!(!module.is_empty(), "ELP emitted an empty module name");
            descriptors.push(descriptor(module, Suffix::Namespace));
            Ok(())
        };
        let kind = match declaration {
            Declaration::Function(x) => {
                namespace(&x.key.fqn.module)?;
                descriptors.push(method(name, x.key.fqn.arity));
                Kind::Function
            }
            Declaration::Macro(x) => {
                namespace(&x.key.module)?;
                let name = match x.key.arity {
                    Some(arity) => format!("{name}/{arity}"),
                    None => name.to_owned(),
                };
                descriptors.push(descriptor(&name, Suffix::Macro));
                Kind::Macro
            }
            Declaration::Record(x) => {
                namespace(&x.key.module)?;
                descriptors.push(descriptor("records", Suffix::Namespace));
                descriptors.push(descriptor(name, Suffix::Type));
                Kind::Struct
            }
            Declaration::Type(x) => {
                namespace(&x.key.module)?;
                let arity = x.key.arity.context("ELP type declaration lacks an arity")?;
                descriptors.push(descriptor("types", Suffix::Namespace));
                descriptors.push(descriptor(&format!("{name}/{arity}"), Suffix::Type));
                Kind::TypeAlias
            }
            Declaration::Header(_) => {
                descriptors.push(descriptor("headers", Suffix::Namespace));
                descriptors.push(descriptor(name, Suffix::Meta));
                Kind::File
            }
            Declaration::Callback(x) => {
                namespace(&x.key.module)?;
                let arity = x
                    .key
                    .arity
                    .context("ELP callback declaration lacks an arity")?;
                descriptors.push(descriptor("callbacks", Suffix::Namespace));
                descriptors.push(method(name, arity));
                Kind::AbstractMethod
            }
            Declaration::RecordField(x) => {
                namespace(&x.key.module)?;
                descriptors.push(descriptor("records", Suffix::Namespace));
                descriptors.push(descriptor(&x.key.record_name, Suffix::Type));
                descriptors.push(descriptor(name, Suffix::Term));
                Kind::Field
            }
            Declaration::Module(_) => {
                namespace(name)?;
                Kind::Module
            }
        };
        let is_otp = self.apps.get(declaration.app()) == Some(&AppType::Otp);
        let manager = if is_otp { "otp" } else { "hex" };
        let resolved_version = self
            .options
            .application_versions
            .get(app)
            .map(String::as_str)
            .or_else(|| {
                is_otp
                    .then_some(self.options.otp_version.as_deref())
                    .flatten()
            });
        let version = match resolved_version {
            Some(version) => {
                validate_package_component("application version", version)?;
                version.replace(' ', "  ")
            }
            None => String::new(),
        };
        let symbol = format_symbol(Symbol {
            scheme: "scip-erlang".into(),
            package: Some(Package {
                manager: manager.into(),
                // The Rust formatter escapes descriptors, but not package components.
                name: app.replace(' ', "  "),
                version,
                ..Default::default()
            })
            .into(),
            descriptors,
            ..Default::default()
        });
        Ok(SymbolInformation {
            symbol,
            display_name: name.into(),
            kind: kind.into(),
            ..Default::default()
        })
    }
}

pub fn syntax_kind(declaration: &Declaration, definition: bool) -> SyntaxKind {
    match declaration {
        Declaration::Function(_) | Declaration::Callback(_) if definition => {
            SyntaxKind::IdentifierFunctionDefinition
        }
        Declaration::Function(_) | Declaration::Callback(_) => SyntaxKind::IdentifierFunction,
        Declaration::Macro(_) if definition => SyntaxKind::IdentifierMacroDefinition,
        Declaration::Macro(_) => SyntaxKind::IdentifierMacro,
        Declaration::Record(_) | Declaration::Type(_) => SyntaxKind::IdentifierType,
        Declaration::Module(_) => SyntaxKind::IdentifierModule,
        Declaration::Header(_) => SyntaxKind::StringLiteral,
        Declaration::RecordField(_) => SyntaxKind::Identifier,
    }
}
