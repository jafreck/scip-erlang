use std::collections::BTreeMap;
use std::fmt;
use std::io::{BufReader, Read};

use anyhow::{Context, Result, ensure};
use serde::de::{DeserializeSeed, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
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

#[derive(Clone, Copy, Debug, Default)]
pub struct ReadOptions {
    /// Fail on unrecognized Glean predicates instead of warning and skipping them.
    pub strict_schema: bool,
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

#[derive(Deserialize)]
struct FileDeclarationsFact {
    #[serde(rename = "file")]
    _file: u32,
    #[serde(rename = "declarations")]
    _declarations: Vec<Declaration>,
}

#[derive(Deserialize)]
struct FileIncludeFact {
    #[serde(rename = "file")]
    _file: u32,
    #[serde(rename = "included")]
    _included: u32,
}

#[derive(Deserialize)]
struct DeclarationTargetFact {
    #[serde(rename = "source")]
    _source: Declaration,
    #[serde(rename = "target")]
    _target: Declaration,
}

struct StreamState {
    facts: Facts,
    has_locations: bool,
    options: ReadOptions,
}

impl StreamState {
    fn push_file(&mut self, file: FileFact) -> std::result::Result<(), String> {
        if let Some(previous) = self.facts.files.insert(file.id, file.key.clone()) {
            if previous != file.key {
                return Err(format!("conflicting paths for file {}", file.id));
            }
        }
        Ok(())
    }

    fn push_lines(&mut self, lines: FileLines) -> std::result::Result<(), String> {
        let id = lines.file;
        if let Some(previous) = self.facts.lines.insert(id, lines) {
            let next = &self.facts.lines[&id];
            if previous.lengths != next.lengths || previous.ends_in_newline != next.ends_in_newline
            {
                return Err(format!("conflicting line metadata for file {id}"));
            }
        }
        Ok(())
    }

    fn push_app(&mut self, app: AppInfo) -> std::result::Result<(), String> {
        if let Some(previous) = self.facts.apps.insert(app.name.clone(), app.type_) {
            if previous != app.type_ {
                return Err(format!("conflicting application {}", app.name));
            }
        }
        Ok(())
    }
}

struct FactSeqSeed<'a, T, F> {
    predicate: &'a str,
    state: &'a mut StreamState,
    handle: F,
    _marker: std::marker::PhantomData<T>,
}

impl<'a, T, F> FactSeqSeed<'a, T, F>
where
    F: FnMut(&mut StreamState, T) -> std::result::Result<(), String>,
{
    fn new(predicate: &'a str, state: &'a mut StreamState, handle: F) -> Self {
        Self {
            predicate,
            state,
            handle,
            _marker: std::marker::PhantomData,
        }
    }
}

impl<'de, T, F> DeserializeSeed<'de> for FactSeqSeed<'_, T, F>
where
    T: Deserialize<'de>,
    F: FnMut(&mut StreamState, T) -> std::result::Result<(), String>,
{
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        struct SeqVisitor<'a, T, F> {
            predicate: &'a str,
            state: &'a mut StreamState,
            handle: F,
            _marker: std::marker::PhantomData<T>,
        }

        impl<'de, T, F> Visitor<'de> for SeqVisitor<'_, T, F>
        where
            T: Deserialize<'de>,
            F: FnMut(&mut StreamState, T) -> std::result::Result<(), String>,
        {
            type Value = ();

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(formatter, "an array of {} facts", self.predicate)
            }

            fn visit_seq<A: SeqAccess<'de>>(
                mut self,
                mut seq: A,
            ) -> std::result::Result<(), A::Error> {
                let mut index = 0usize;
                while let Some(item) = seq.next_element::<T>().map_err(|err| {
                    serde::de::Error::custom(format!(
                        "invalid {} fact #{index}: {err}",
                        self.predicate
                    ))
                })? {
                    (self.handle)(self.state, item).map_err(serde::de::Error::custom)?;
                    index += 1;
                }
                Ok(())
            }
        }

        deserializer.deserialize_seq(SeqVisitor {
            predicate: self.predicate,
            state: self.state,
            handle: self.handle,
            _marker: std::marker::PhantomData,
        })
    }
}

struct NonEmptyCheckSeed;

impl<'de> DeserializeSeed<'de> for NonEmptyCheckSeed {
    type Value = bool;

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<bool, D::Error> {
        struct NonEmptyVisitor;
        impl<'de> Visitor<'de> for NonEmptyVisitor {
            type Value = bool;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a facts array")
            }
            fn visit_seq<A: SeqAccess<'de>>(
                self,
                mut seq: A,
            ) -> std::result::Result<bool, A::Error> {
                let mut non_empty = false;
                while seq.next_element::<IgnoredAny>()?.is_some() {
                    non_empty = true;
                }
                Ok(non_empty)
            }
        }
        deserializer.deserialize_seq(NonEmptyVisitor)
    }
}

struct PredicateFactsSeed<'a> {
    predicate: &'a str,
    state: &'a mut StreamState,
}

impl<'de> DeserializeSeed<'de> for PredicateFactsSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        let predicate = self.predicate;
        let state = self.state;
        match predicate {
            "src.File" => FactSeqSeed::<FileFact, _>::new(predicate, state, |s, f| s.push_file(f))
                .deserialize(deserializer),
            "src.FileLines" => {
                FactSeqSeed::<Key<FileLines>, _>::new(predicate, state, |s, f| s.push_lines(f.key))
                    .deserialize(deserializer)
            }
            "erlang.FunctionDeclaration.2" => {
                FactSeqSeed::<Key<Function>, _>::new(predicate, state, |s, key| {
                    s.facts.declarations.push(Declaration::Function(key));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.MacroDeclaration.2"
            | "erlang.RecordDeclaration.2"
            | "erlang.TypeDeclaration.2"
            | "erlang.CallbackDeclaration.2" => {
                FactSeqSeed::<Key<Named>, _>::new(predicate, state, |s, key| {
                    s.facts.declarations.push(match predicate {
                        "erlang.MacroDeclaration.2" => Declaration::Macro(key),
                        "erlang.RecordDeclaration.2" => Declaration::Record(key),
                        "erlang.TypeDeclaration.2" => Declaration::Type(key),
                        _ => Declaration::Callback(key),
                    });
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.HeaderDeclaration.2" => {
                FactSeqSeed::<Key<Header>, _>::new(predicate, state, |s, key| {
                    s.facts.declarations.push(Declaration::Header(key));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.RecordFieldDeclaration.2" => {
                FactSeqSeed::<Key<RecordField>, _>::new(predicate, state, |s, key| {
                    s.facts.declarations.push(Declaration::RecordField(key));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.ModuleDeclaration.2" => {
                FactSeqSeed::<Key<Module>, _>::new(predicate, state, |s, key| {
                    s.facts.declarations.push(Declaration::Module(key));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.FunctionDefinition.2" => {
                FactSeqSeed::<Key<EntityDefinition<Function>>, _>::new(predicate, state, |s, f| {
                    s.facts
                        .definitions
                        .push(f.key.normalize(Declaration::Function));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.MacroDefinition.2"
            | "erlang.RecordDefinition.2"
            | "erlang.TypeDefinition.2"
            | "erlang.CallbackDefinition.2" => {
                FactSeqSeed::<Key<EntityDefinition<Named>>, _>::new(predicate, state, |s, d| {
                    s.facts
                        .definitions
                        .push(d.key.normalize(|key| match predicate {
                            "erlang.MacroDefinition.2" => Declaration::Macro(key),
                            "erlang.RecordDefinition.2" => Declaration::Record(key),
                            "erlang.TypeDefinition.2" => Declaration::Type(key),
                            _ => Declaration::Callback(key),
                        }));
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.ModuleDefinition.2" => {
                FactSeqSeed::<Key<ModuleDefinition>, _>::new(predicate, state, |s, d| {
                    s.facts.module_definitions.push(d.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.DeclarationLocation.2" => {
                state.has_locations = true;
                FactSeqSeed::<Key<Location>, _>::new(predicate, state, |s, loc| {
                    s.facts.locations.push(loc.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.XRefsByFile.2" => {
                FactSeqSeed::<Key<XRefs>, _>::new(predicate, state, |s, x| {
                    s.facts.xrefs.push(x.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.VarXRefsByFile.2" => {
                FactSeqSeed::<Key<VarXRefs>, _>::new(predicate, state, |s, x| {
                    s.facts.var_xrefs.push(x.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.VarLocation.2" => {
                FactSeqSeed::<Key<VarLocation>, _>::new(predicate, state, |s, x| {
                    s.facts.var_locations.push(x.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.DeclarationComment.2" => {
                FactSeqSeed::<Key<Comment>, _>::new(predicate, state, |s, c| {
                    s.facts.comments.push(c.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.MacroUsageLocation.2" => {
                FactSeqSeed::<Key<MacroUsageLocation>, _>::new(predicate, state, |s, m| {
                    s.facts.macro_usages.push(m.key);
                    Ok(())
                })
                .deserialize(deserializer)
            }
            "erlang.AppInfo.2" => {
                FactSeqSeed::<Key<AppInfo>, _>::new(predicate, state, |s, a| s.push_app(a.key))
                    .deserialize(deserializer)
            }
            "erlang.VarDeclaration.2" => {
                FactSeqSeed::<Key<Variable>, _>::new(predicate, state, |_, _| Ok(()))
                    .deserialize(deserializer)
            }
            "erlang.MacroUsage.2" => {
                FactSeqSeed::<Key<MacroUsage>, _>::new(predicate, state, |_, _| Ok(()))
                    .deserialize(deserializer)
            }
            "erlang.FileDeclarations.2" => {
                FactSeqSeed::<Key<FileDeclarationsFact>, _>::new(predicate, state, |_, _| Ok(()))
                    .deserialize(deserializer)
            }
            "erlang.FileIncludes.2" => {
                FactSeqSeed::<Key<FileIncludeFact>, _>::new(predicate, state, |_, _| Ok(()))
                    .deserialize(deserializer)
            }
            "erlang.DeclarationTarget.2" => {
                FactSeqSeed::<Key<DeclarationTargetFact>, _>::new(predicate, state, |_, _| Ok(()))
                    .deserialize(deserializer)
            }
            "erlang.ErlangToThrift.2" => {
                if NonEmptyCheckSeed.deserialize(deserializer)? {
                    state.facts.warnings.push(
                        "ELP's Erlang-to-Thrift bridge is not represented in SCIP; generated \
                         declarations without Erlang source locations remain external symbols"
                            .into(),
                    );
                }
                Ok(())
            }
            _ => {
                if state.options.strict_schema {
                    Err(serde::de::Error::custom(format!(
                        "unsupported Glean predicate {predicate:?}; expected ELP's erlang.2 schema"
                    )))
                } else {
                    let _ = IgnoredAny::deserialize(deserializer)?;
                    state.facts.warnings.push(format!(
                        "skipping unrecognized ELP Glean predicate {predicate:?}; \
                         consider updating scip-erlang"
                    ));
                    Ok(())
                }
            }
        }
    }
}

fn replay_buffered_facts<E: serde::de::Error>(
    predicate: &str,
    facts: Value,
    state: &mut StreamState,
) -> std::result::Result<(), E> {
    PredicateFactsSeed { predicate, state }
        .deserialize(facts)
        .map_err(serde::de::Error::custom)
}

struct GroupSeed<'a> {
    state: &'a mut StreamState,
}

impl<'de> DeserializeSeed<'de> for GroupSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        struct GroupVisitor<'a> {
            state: &'a mut StreamState,
        }

        impl<'de> Visitor<'de> for GroupVisitor<'_> {
            type Value = ();

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a Glean predicate group object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<(), A::Error> {
                let mut predicate: Option<String> = None;
                let mut buffered_facts: Option<Value> = None;
                let mut saw_facts = false;

                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "predicate" => {
                            if predicate.is_some() {
                                return Err(serde::de::Error::duplicate_field("predicate"));
                            }
                            let name: String = map.next_value()?;
                            if let Some(facts) = buffered_facts.take() {
                                replay_buffered_facts(&name, facts, self.state)?;
                            }
                            predicate = Some(name);
                        }
                        "facts" => {
                            if saw_facts {
                                return Err(serde::de::Error::duplicate_field("facts"));
                            }
                            saw_facts = true;
                            if let Some(name) = predicate.as_deref() {
                                map.next_value_seed(PredicateFactsSeed {
                                    predicate: name,
                                    state: self.state,
                                })?;
                            } else {
                                // Rare fallback when "facts" precedes "predicate" in the object.
                                buffered_facts = Some(map.next_value()?);
                            }
                        }
                        _ => {
                            let _: IgnoredAny = map.next_value()?;
                        }
                    }
                }

                if predicate.is_none() {
                    return Err(serde::de::Error::missing_field("predicate"));
                }
                if !saw_facts {
                    return Err(serde::de::Error::missing_field("facts"));
                }
                Ok(())
            }
        }

        deserializer.deserialize_map(GroupVisitor { state: self.state })
    }
}

struct RootSeqSeed<'a> {
    state: &'a mut StreamState,
}

impl<'de> DeserializeSeed<'de> for RootSeqSeed<'_> {
    type Value = ();

    fn deserialize<D: Deserializer<'de>>(
        self,
        deserializer: D,
    ) -> std::result::Result<(), D::Error> {
        struct RootSeqVisitor<'a> {
            state: &'a mut StreamState,
        }

        impl<'de> Visitor<'de> for RootSeqVisitor<'_> {
            type Value = ();

            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a top-level JSON array of Glean predicate groups")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<(), A::Error> {
                while seq
                    .next_element_seed(GroupSeed { state: self.state })?
                    .is_some()
                {}
                Ok(())
            }
        }

        deserializer.deserialize_seq(RootSeqVisitor { state: self.state })
    }
}

fn deserialize_stream<R: Read>(reader: R, options: ReadOptions) -> Result<StreamState> {
    let mut deserializer = serde_json::Deserializer::from_reader(BufReader::new(reader));
    let mut state = StreamState {
        facts: Facts::default(),
        has_locations: false,
        options,
    };
    RootSeqSeed { state: &mut state }
        .deserialize(&mut deserializer)
        .map_err(|err| anyhow::anyhow!("invalid ELP Glean JSON: {err}"))?;
    deserializer
        .end()
        .context("trailing data after ELP Glean JSON")?;
    Ok(state)
}

impl Facts {
    pub fn read(reader: impl Read) -> Result<Self> {
        Self::read_with_options(reader, ReadOptions::default())
    }

    pub fn read_with_options(reader: impl Read, options: ReadOptions) -> Result<Self> {
        let state = deserialize_stream(reader, options)?;
        ensure!(
            !state.facts.files.is_empty(),
            "ELP exported no source files"
        );
        ensure!(
            state.has_locations,
            "missing erlang.DeclarationLocation.2; use a compatible ELP release"
        );
        Ok(state.facts)
    }
}
