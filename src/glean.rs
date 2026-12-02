use std::collections::BTreeMap;
use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Clone, Debug, Deserialize)]
pub struct Key<T> {
    pub key: T,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
pub struct Span {
    pub start: u32,
    pub length: u32,
}

impl Span {
    pub fn end(self) -> Result<u32> {
        self.start
            .checked_add(self.length)
            .context("source span overflows a 32-bit byte offset")
    }

    pub fn contains(self, other: Self) -> bool {
        self.start <= other.start
            && u64::from(self.start) + u64::from(self.length)
                >= u64::from(other.start) + u64::from(other.length)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct FunctionName {
    pub module: String,
    pub name: String,
    pub arity: u32,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Function {
    pub fqn: FunctionName,
    pub app: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Named {
    pub name: String,
    pub module: String,
    pub app: String,
    pub arity: Option<u32>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Header {
    pub name: String,
    pub app: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RecordField {
    pub record_name: String,
    pub field_name: String,
    pub module: String,
    pub app: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Module {
    pub file: u32,
    pub name: String,
    pub app: String,
}

#[derive(Clone, Debug, Deserialize)]
pub enum Declaration {
    #[serde(rename = "func")]
    Function(Key<Function>),
    #[serde(rename = "macro_")]
    Macro(Key<Named>),
    #[serde(rename = "record_")]
    Record(Key<Named>),
    #[serde(rename = "type_")]
    Type(Key<Named>),
    #[serde(rename = "header_")]
    Header(Key<Header>),
    #[serde(rename = "callback_")]
    Callback(Key<Named>),
    #[serde(rename = "record_field")]
    RecordField(Key<RecordField>),
    #[serde(rename = "module_")]
    Module(Key<Module>),
}

impl Declaration {
    pub fn app(&self) -> &str {
        match self {
            Self::Function(x) => &x.key.app,
            Self::Macro(x) | Self::Record(x) | Self::Type(x) | Self::Callback(x) => &x.key.app,
            Self::Header(x) => &x.key.app,
            Self::RecordField(x) => &x.key.app,
            Self::Module(x) => &x.key.app,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Function(x) => &x.key.fqn.name,
            Self::Macro(x) | Self::Record(x) | Self::Type(x) | Self::Callback(x) => &x.key.name,
            Self::Header(x) => &x.key.name,
            Self::RecordField(x) => &x.key.field_name,
            Self::Module(x) => &x.key.name,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct FileFact {
    pub id: u32,
    pub key: String,
}

#[derive(Debug, Deserialize)]
pub struct FileLines {
    pub file: u32,
    pub lengths: Vec<u32>,
    #[serde(rename = "endsInNewline")]
    pub ends_in_newline: bool,
}

#[derive(Debug, Deserialize)]
pub struct Location {
    pub declaration: Declaration,
    pub file: u32,
    pub span: Span,
}

#[derive(Debug, Deserialize)]
pub struct XRef {
    pub target: Declaration,
    pub source: Span,
}

#[derive(Debug, Deserialize)]
pub struct XRefs {
    pub file: u32,
    pub xrefs: Vec<XRef>,
}

#[derive(Debug, Deserialize)]
pub struct VarXRef {
    pub target_name: String,
    pub target_span_start: u32,
    pub sources: Vec<Span>,
}

#[derive(Debug, Deserialize)]
pub struct VarXRefs {
    pub file: u32,
    pub xrefs: Vec<VarXRef>,
}

#[derive(Debug, Deserialize)]
pub struct Variable {
    pub name: String,
    pub module: String,
    pub app: String,
    pub span_start: u32,
    pub type_text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct VarLocation {
    pub var_: Key<Variable>,
    pub file: u32,
    pub span: Span,
}

#[derive(Debug, Deserialize)]
pub struct Comment {
    pub declaration: Declaration,
    pub file: u32,
    pub span: Span,
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EntityDefinition<T> {
    pub declaration: Key<T>,
    pub spec_text: Option<String>,
    pub definition_text: Option<String>,
    pub deprecated: Option<String>,
    pub exported: Option<bool>,
    pub opaque: Option<bool>,
    pub optional_: Option<bool>,
    pub is_nif: Option<bool>,
    pub is_on_load: Option<bool>,
}

#[derive(Debug)]
pub struct Definition {
    pub declaration: Declaration,
    pub signature: Option<String>,
    pub documentation: Vec<String>,
    pub deprecated: bool,
}

impl<T> EntityDefinition<T> {
    fn normalize(self, wrap: impl FnOnce(Key<T>) -> Declaration) -> Definition {
        let mut documentation = Vec::new();
        if self.exported == Some(true) {
            documentation.push("Exported.".into());
        }
        if self.opaque == Some(true) {
            documentation.push("Opaque type.".into());
        }
        if self.optional_ == Some(true) {
            documentation.push("Optional behaviour callback.".into());
        }
        if self.is_nif == Some(true) {
            documentation.push("Native implemented function (NIF).".into());
        }
        if self.is_on_load == Some(true) {
            documentation.push("Module on-load function.".into());
        }
        if let Some(reason) = &self.deprecated {
            documentation.push(format!("Deprecated: {reason}"));
        }
        Definition {
            declaration: wrap(self.declaration),
            signature: self.spec_text.or(self.definition_text),
            documentation,
            deprecated: self.deprecated.is_some(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ModuleDefinition {
    pub declaration: Key<Module>,
    pub behaviours: Vec<String>,
    pub exports: Vec<Key<Function>>,
    pub exdoc_link: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "u32")]
pub enum AppType {
    FirstParty,
    Otp,
    ThirdParty,
}

impl TryFrom<u32> for AppType {
    type Error = String;

    fn try_from(value: u32) -> std::result::Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::FirstParty),
            1 => Ok(Self::Otp),
            2 => Ok(Self::ThirdParty),
            _ => Err(format!("unsupported ELP application type {value}")),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct AppInfo {
    pub name: String,
    pub type_: AppType,
}

#[derive(Debug, Deserialize)]
pub struct MacroUsage {
    pub name: String,
    pub module: String,
    pub app: String,
    pub arity: Option<u32>,
    pub expansion: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct MacroUsageLocation {
    pub usage: Key<MacroUsage>,
    pub file: u32,
    pub span: Span,
}

#[derive(Debug, Deserialize)]
struct RawGroup {
    predicate: String,
    facts: Vec<Value>,
}

#[derive(Debug, Default)]
pub struct Facts {
    pub files: BTreeMap<u32, String>,
    pub lines: BTreeMap<u32, FileLines>,
    pub declarations: Vec<Declaration>,
    pub definitions: Vec<Definition>,
    pub module_definitions: Vec<ModuleDefinition>,
    pub locations: Vec<Location>,
    pub xrefs: Vec<XRefs>,
    pub var_xrefs: Vec<VarXRefs>,
    pub var_locations: Vec<VarLocation>,
    pub comments: Vec<Comment>,
    pub apps: BTreeMap<String, AppType>,
    pub macro_usages: Vec<MacroUsageLocation>,
    pub warnings: Vec<String>,
}

fn keys<T: DeserializeOwned>(group: &RawGroup) -> Result<Vec<T>> {
    group
        .facts
        .iter()
        .enumerate()
        .map(|(index, fact)| {
            serde_json::from_value::<Key<T>>(fact.clone())
                .map(|x| x.key)
                .with_context(|| format!("invalid {} fact #{index}", group.predicate))
        })
        .collect()
}

impl Facts {
    pub fn read(reader: impl Read) -> Result<Self> {
        let groups: Vec<RawGroup> =
            serde_json::from_reader(reader).context("invalid ELP Glean JSON")?;
        let mut result = Self::default();
        let mut has_locations = false;
        for group in groups {
            let predicate = group.predicate.as_str();
            match predicate {
                "src.File" => {
                    for fact in &group.facts {
                        let file: FileFact = serde_json::from_value(fact.clone())
                            .context("invalid src.File fact")?;
                        if let Some(previous) = result.files.insert(file.id, file.key.clone()) {
                            ensure!(
                                previous == file.key,
                                "conflicting paths for file {}",
                                file.id
                            );
                        }
                    }
                }
                "src.FileLines" => {
                    for lines in keys::<FileLines>(&group)? {
                        if let Some(previous) = result.lines.insert(lines.file, lines) {
                            let next = &result.lines[&previous.file];
                            ensure!(
                                previous.lengths == next.lengths
                                    && previous.ends_in_newline == next.ends_in_newline,
                                "conflicting line metadata for file {}",
                                previous.file
                            );
                        }
                    }
                }
                "erlang.FunctionDeclaration.2" => result.declarations.extend(
                    keys::<Function>(&group)?
                        .into_iter()
                        .map(|key| Declaration::Function(Key { key })),
                ),
                "erlang.MacroDeclaration.2"
                | "erlang.RecordDeclaration.2"
                | "erlang.TypeDeclaration.2"
                | "erlang.CallbackDeclaration.2" => {
                    for key in keys::<Named>(&group)? {
                        let key = Key { key };
                        result.declarations.push(match predicate {
                            "erlang.MacroDeclaration.2" => Declaration::Macro(key),
                            "erlang.RecordDeclaration.2" => Declaration::Record(key),
                            "erlang.TypeDeclaration.2" => Declaration::Type(key),
                            _ => Declaration::Callback(key),
                        });
                    }
                }
                "erlang.HeaderDeclaration.2" => result.declarations.extend(
                    keys::<Header>(&group)?
                        .into_iter()
                        .map(|key| Declaration::Header(Key { key })),
                ),
                "erlang.RecordFieldDeclaration.2" => result.declarations.extend(
                    keys::<RecordField>(&group)?
                        .into_iter()
                        .map(|key| Declaration::RecordField(Key { key })),
                ),
                "erlang.ModuleDeclaration.2" => result.declarations.extend(
                    keys::<Module>(&group)?
                        .into_iter()
                        .map(|key| Declaration::Module(Key { key })),
                ),
                "erlang.FunctionDefinition.2" => result.definitions.extend(
                    keys::<EntityDefinition<Function>>(&group)?
                        .into_iter()
                        .map(|x| x.normalize(Declaration::Function)),
                ),
                "erlang.MacroDefinition.2"
                | "erlang.RecordDefinition.2"
                | "erlang.TypeDefinition.2"
                | "erlang.CallbackDefinition.2" => {
                    for definition in keys::<EntityDefinition<Named>>(&group)? {
                        result
                            .definitions
                            .push(definition.normalize(|key| match predicate {
                                "erlang.MacroDefinition.2" => Declaration::Macro(key),
                                "erlang.RecordDefinition.2" => Declaration::Record(key),
                                "erlang.TypeDefinition.2" => Declaration::Type(key),
                                _ => Declaration::Callback(key),
                            }));
                    }
                }
                "erlang.ModuleDefinition.2" => {
                    result.module_definitions.extend(keys(&group)?);
                }
                "erlang.DeclarationLocation.2" => {
                    has_locations = true;
                    result.locations.extend(keys(&group)?);
                }
                "erlang.XRefsByFile.2" => result.xrefs.extend(keys(&group)?),
                "erlang.VarXRefsByFile.2" => result.var_xrefs.extend(keys(&group)?),
                "erlang.VarLocation.2" => result.var_locations.extend(keys(&group)?),
                "erlang.DeclarationComment.2" => result.comments.extend(keys(&group)?),
                "erlang.MacroUsageLocation.2" => result.macro_usages.extend(keys(&group)?),
                "erlang.AppInfo.2" => {
                    for app in keys::<AppInfo>(&group)? {
                        if let Some(previous) = result.apps.insert(app.name.clone(), app.type_) {
                            ensure!(
                                previous == app.type_,
                                "conflicting application {}",
                                app.name
                            );
                        }
                    }
                }
                "erlang.VarDeclaration.2" => {
                    keys::<Variable>(&group)?;
                }
                "erlang.MacroUsage.2" => {
                    keys::<MacroUsage>(&group)?;
                }
                "erlang.FileDeclarations.2" => {
                    #[derive(Deserialize)]
                    struct FileDeclarations {
                        #[serde(rename = "file")]
                        _file: u32,
                        #[serde(rename = "declarations")]
                        _declarations: Vec<Declaration>,
                    }
                    keys::<FileDeclarations>(&group)?;
                }
                "erlang.FileIncludes.2" => {
                    #[derive(Deserialize)]
                    struct Include {
                        #[serde(rename = "file")]
                        _file: u32,
                        #[serde(rename = "included")]
                        _included: u32,
                    }
                    keys::<Include>(&group)?;
                }
                "erlang.DeclarationTarget.2" => {
                    #[derive(Deserialize)]
                    struct Target {
                        #[serde(rename = "source")]
                        _source: Declaration,
                        #[serde(rename = "target")]
                        _target: Declaration,
                    }
                    keys::<Target>(&group)?;
                }
                "erlang.ErlangToThrift.2" if group.facts.is_empty() => {}
                "erlang.ErlangToThrift.2" => result.warnings.push(
                    "ELP's Erlang-to-Thrift bridge is not represented in SCIP; generated \
                     declarations without Erlang source locations remain external symbols"
                        .into(),
                ),
                _ => bail!(
                    "unsupported Glean predicate {predicate:?}; expected ELP's erlang.2 schema"
                ),
            }
        }
        ensure!(!result.files.is_empty(), "ELP exported no source files");
        ensure!(
            has_locations,
            "missing erlang.DeclarationLocation.2; use a compatible ELP release"
        );
        Ok(result)
    }
}
