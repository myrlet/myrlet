//! Test-only coupling between Rust protocol DTOs and the generated OpenAPI schemas.
//!
//! The route table already couples paths to `ROUTE_SPECS`. This module closes the other
//! half of the drift contract: every component schema is checked against the actual
//! `crates/protocol` wire definition parsed from source (fields, serde renames, optionality,
//! discriminators, enum variants), and every protocol wire type must be either schema-backed
//! or explicitly classified as non-HTTP. Adding or renaming an optional DTO field, changing
//! its type, or introducing an uncovered request/response DTO fails the test suite until
//! the schema registry and `docs/api/openapi.yaml` are regenerated.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use syn::punctuated::Punctuated;
use syn::{
    Attribute, Expr, Fields, GenericArgument, GenericParam, Lit, Meta, PathArguments, Token, Type,
    Visibility,
};

/// Components whose wire shape is a plain validated string rather than a protocol type.
const STRING_PATTERN_SCHEMAS: &[&str] = &[
    "AdminCredentialId",
    "ArtifactId",
    "CapabilityName",
    "DocumentId",
    "LinkId",
    "MessageId",
    "PromptId",
    "Sha256",
    "WebhookId",
];

/// Protocol wire types that are not part of the public Hub HTTP JSON API.
///
/// Every entry is a deliberate classification: WebSocket frames, local CLI IPC, local
/// credential/config files, the rendered Context document, or query parameters documented
/// as operation parameters. A new protocol wire type fails the coverage test until it is
/// either given a checked OpenAPI schema or classified here.
const NON_HTTP_WIRE_TYPES: &[(&str, &str)] = &[
    ("AdminCredentials", "local Admin CLI credential file format"),
    (
        "ArchiveMetadata",
        "decoded query parameters, documented on uploadArchive",
    ),
    (
        "ArtifactRegistrationRequest",
        "decoded query parameters, documented on uploadArtifact",
    ),
    (
        "BackupSummary",
        "compact Hub-local backup receipt in the local Admin CLI reply",
    ),
    (
        "PruneSummary",
        "compact Hub-local prune receipt in the local Admin CLI reply",
    ),
    (
        "CapabilityChangedPayload",
        "SSE/WS invalidation event payload",
    ),
    (
        "ContextSection",
        "rendered `myrlet context` document, never an HTTP body",
    ),
    (
        "ContextTask",
        "rendered `myrlet context` document, never an HTTP body",
    ),
    ("DeliverableOutcome", "local Worker CLI IPC outcome"),
    (
        "ExecutionRef",
        "Worker-local execution handle, never an HTTP body",
    ),
    ("HubHeartbeatAckPayload", "WebSocket payload"),
    ("HubWakeupPayload", "WebSocket payload"),
    ("HubWelcomePayload", "WebSocket payload"),
    ("LocalAdminCommand", "local CLI admin IPC frame"),
    ("LocalAdminReply", "local CLI admin IPC frame"),
    ("LocalCommand", "local Worker CLI IPC frame"),
    ("LocalReply", "local Worker CLI IPC frame"),
    (
        "ProgressSummary",
        "Worker-local Progress display summary, never an HTTP body",
    ),
    (
        "RoleDefinition",
        "static Role blueprint storage projection; putRole uses PutRoleRequest",
    ),
    (
        "ScheduleChangedPayload",
        "SSE/WS invalidation event payload",
    ),
    ("SpaceChangedPayload", "SSE/WS invalidation event payload"),
    ("TaskCancelPayload", "WebSocket payload"),
    ("TaskCancelledAckPayload", "WebSocket payload"),
    ("TaskCancelledPayload", "WebSocket payload"),
    (
        "TaskContext",
        "rendered `myrlet context` document, never an HTTP body",
    ),
    ("TaskControlPayload", "WebSocket payload"),
    (
        "TaskOwnerChangedPayload",
        "SSE/WS invalidation event payload",
    ),
    (
        "TaskReference",
        "bundle-local generic reference; serialises as a string",
    ),
    ("WorkerBinding", "local Worker credentials file format"),
    ("WorkerByePayload", "WebSocket payload"),
    ("WorkerHeartbeatPayload", "WebSocket payload"),
    ("WorkerHelloPayload", "WebSocket payload"),
    ("WorkerUpdatedPayload", "SSE/WS invalidation event payload"),
    ("WorkerWireEnvelope", "WebSocket frame envelope"),
    ("WorkerWireKind", "WebSocket frame kind"),
];

pub(crate) fn assert_coupling(document: &Value) {
    let catalog = Catalog::load();
    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("components.schemas must be an object");
    let view = SchemaView { schemas };
    let (request, response) = reachability(document);

    let mut checked = BTreeSet::new();
    let mut errors = catalog.problems.clone();
    let mut flatten_covered = BTreeSet::new();

    for name in schemas.keys() {
        if let Some(def) = catalog.types.get(name) {
            let direction = direction_for(name, &request, &response);
            let result = match &def.kind {
                TypeKind::Struct { .. } => check_struct(
                    &catalog,
                    &view,
                    name,
                    &schemas[name],
                    direction,
                    &mut flatten_covered,
                ),
                TypeKind::Enum { .. } | TypeKind::TokenEnum(_) => {
                    check_enum(&catalog, &view, name, &schemas[name], direction)
                }
                TypeKind::OpaqueString => check_string_pattern(&view, name, &schemas[name], true)
                    .map(|()| BTreeSet::new()),
            };
            match result {
                Ok(extra) => {
                    checked.insert(name.clone());
                    checked.extend(extra);
                }
                Err(message) => errors.push(format!("{name}: {message}")),
            }
        } else if STRING_PATTERN_SCHEMAS.contains(&name.as_str()) {
            if let Err(message) = check_string_pattern(&view, name, &schemas[name], true) {
                errors.push(format!("{name}: {message}"));
            } else {
                checked.insert(name.clone());
            }
        }
    }

    for name in schemas.keys() {
        if !checked.contains(name) && !errors.iter().any(|e| e.starts_with(&format!("{name}:"))) {
            errors.push(format!("{name}: component schema is not classified"));
        }
    }

    // Every protocol wire type must be accounted for: a checked schema, a flattened
    // struct whose fields are covered by its parent, or an explicit non-HTTP entry.
    let allowlist: BTreeMap<&str, &str> = NON_HTTP_WIRE_TYPES.iter().copied().collect();
    for (name, def) in &catalog.types {
        if !def.wire {
            continue;
        }
        if checked.contains(name) || flatten_covered.contains(name) {
            continue;
        }
        if allowlist.contains_key(name.as_str()) {
            continue;
        }
        errors.push(format!(
            "{name}: protocol wire type has no OpenAPI schema and is not classified in NON_HTTP_WIRE_TYPES"
        ));
    }
    for (name, reason) in NON_HTTP_WIRE_TYPES {
        match catalog.types.get(*name) {
            None => errors.push(format!(
                "{name}: stale NON_HTTP_WIRE_TYPES entry ({reason})"
            )),
            Some(def) if !def.wire => errors.push(format!(
                "{name}: NON_HTTP_WIRE_TYPES entry is not a wire type ({reason})"
            )),
            Some(_) if schemas.contains_key(*name) => errors.push(format!(
                "{name}: NON_HTTP_WIRE_TYPES entry has a component schema"
            )),
            Some(_) => {}
        }
    }

    assert!(
        errors.is_empty(),
        "OpenAPI DTO coupling failed ({} issue(s)):\n  {}",
        errors.len(),
        errors.join("\n  ")
    );
}

fn direction_for(name: &str, request: &BTreeSet<String>, response: &BTreeSet<String>) -> Direction {
    match (request.contains(name), response.contains(name)) {
        (true, false) => Direction::Input,
        (false, true) => Direction::Output,
        (true, true) => Direction::Both,
        (false, false) => Direction::Both,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Input,
    Output,
    Both,
}

/// Request DTOs whose Rust validation requires a field that serde itself accepts as
/// optional. `(schema, field, reason)` entries keep those strengthened requirements tied
/// to the validation rule; a stale entry is reported when the schema no longer requires it.
const VALIDATION_REQUIRED_FIELDS: &[(&str, &[&str], &str)] = &[
    (
        "ResultReportRequest",
        &["text"],
        "validate() rejects an omitted `text` (MissingText)",
    ),
    (
        "UpdateSpaceRequest",
        &["name"],
        "validate() rejects an empty update (EmptyUpdate)",
    ),
];

// ---------------------------------------------------------------------------
// Protocol source catalog
// ---------------------------------------------------------------------------

struct Catalog {
    types: BTreeMap<String, TypeDef>,
    problems: Vec<String>,
}

impl Catalog {
    fn load() -> Self {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../crates/protocol/src");
        let mut files = Vec::new();
        collect_rust_files(&root, &mut files);
        files.sort();
        let mut types = BTreeMap::new();
        let mut problems = Vec::new();
        for path in files {
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
            let file = syn::parse_file(&source)
                .unwrap_or_else(|error| panic!("parse {}: {error}", path.display()));
            collect_file(&file, &mut types, &mut problems);
        }
        Self { types, problems }
    }
}

fn collect_rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
    {
        let path = entry.expect("directory entry").path();
        if path.is_dir() {
            if path.file_name().and_then(|name| name.to_str()) == Some("tests") {
                continue;
            }
            collect_rust_files(&path, out);
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if name == "tests.rs" {
                continue;
            }
            out.push(path);
        }
    }
}

fn collect_file(file: &syn::File, out: &mut BTreeMap<String, TypeDef>, problems: &mut Vec<String>) {
    let mut manual: BTreeMap<String, (bool, bool)> = BTreeMap::new();
    for item in &file.items {
        let syn::Item::Impl(item_impl) = item else {
            continue;
        };
        let Some((_, trait_path, _)) = &item_impl.trait_ else {
            continue;
        };
        let trait_name = trait_path
            .segments
            .last()
            .map(|segment| segment.ident.to_string());
        let Some(Type::Path(self_ty)) = Some(item_impl.self_ty.as_ref()) else {
            continue;
        };
        let name = match self_ty.path.segments.last() {
            Some(segment) => segment.ident.to_string(),
            None => continue,
        };
        let entry = manual.entry(name).or_default();
        match trait_name.as_deref() {
            Some("Serialize") => entry.0 = true,
            Some("Deserialize") => entry.1 = true,
            _ => {}
        }
    }

    for item in &file.items {
        match item {
            syn::Item::Struct(item_struct) => {
                if !is_public(&item_struct.vis) {
                    continue;
                }
                let name = item_struct.ident.to_string();
                let (derive_ser, derive_de) = derives(&item_struct.attrs);
                let (manual_ser, manual_de) = manual.get(&name).copied().unwrap_or_default();
                let wire = derive_ser || derive_de || manual_ser || manual_de;
                if !wire {
                    continue;
                }
                let container = parse_container_attrs(&item_struct.attrs);
                let generics = generic_params(&item_struct.generics);
                let kind = match &item_struct.fields {
                    Fields::Unnamed(fields)
                        if fields.unnamed.len() == 1
                            && !derive_ser
                            && !derive_de
                            && matches!(parse_type(&fields.unnamed[0].ty), WireType::String) =>
                    {
                        TypeKind::OpaqueString
                    }
                    _ => {
                        let mut fields = Vec::new();
                        if let Fields::Named(named) = &item_struct.fields {
                            for field in &named.named {
                                let Some(ident) = &field.ident else { continue };
                                let attrs = parse_field_attrs(&field.attrs);
                                fields.push(FieldDef {
                                    name: ident.to_string(),
                                    attrs,
                                    ty: parse_type(&field.ty),
                                });
                            }
                        }
                        TypeKind::Struct { container, fields }
                    }
                };
                out.insert(
                    name,
                    TypeDef {
                        wire: true,
                        generics,
                        kind,
                    },
                );
            }
            syn::Item::Enum(item_enum) => {
                if !is_public(&item_enum.vis) {
                    continue;
                }
                let name = item_enum.ident.to_string();
                let (derive_ser, derive_de) = derives(&item_enum.attrs);
                let (manual_ser, manual_de) = manual.get(&name).copied().unwrap_or_default();
                let wire = derive_ser || derive_de || manual_ser || manual_de;
                if !wire {
                    continue;
                }
                let container = parse_container_attrs(&item_enum.attrs);
                let generics = generic_params(&item_enum.generics);
                let kind = if !derive_ser && !derive_de && (manual_ser || manual_de) {
                    TypeKind::OpaqueString
                } else {
                    let variants = item_enum
                        .variants
                        .iter()
                        .filter_map(|variant| {
                            let attrs = parse_variant_attrs(&variant.attrs);
                            if attrs.skip {
                                return None;
                            }
                            let fields = match &variant.fields {
                                Fields::Named(named) => VariantFields::Struct(
                                    named
                                        .named
                                        .iter()
                                        .filter_map(|field| {
                                            let ident = field.ident.as_ref()?;
                                            Some(FieldDef {
                                                name: ident.to_string(),
                                                attrs: parse_field_attrs(&field.attrs),
                                                ty: parse_type(&field.ty),
                                            })
                                        })
                                        .collect(),
                                ),
                                Fields::Unnamed(unnamed) => VariantFields::Tuple(
                                    unnamed
                                        .unnamed
                                        .iter()
                                        .map(|field| parse_type(&field.ty))
                                        .collect(),
                                ),
                                Fields::Unit => VariantFields::Unit,
                            };
                            Some(VariantDef {
                                name: variant.ident.to_string(),
                                attrs,
                                fields,
                            })
                        })
                        .collect();
                    TypeKind::Enum {
                        container,
                        variants,
                    }
                };
                out.insert(
                    name,
                    TypeDef {
                        wire: true,
                        generics,
                        kind,
                    },
                );
            }
            syn::Item::Macro(item_macro) => {
                let is_canonical = item_macro.mac.path.is_ident("define_canonical_id");
                let is_id = item_macro.mac.path.is_ident("define_id");
                if is_canonical || is_id {
                    let ident = item_macro
                        .mac
                        .parse_body_with(|input: syn::parse::ParseStream| {
                            let _ = input.call(Attribute::parse_outer)?;
                            let ident: syn::Ident = input.parse()?;
                            Ok(ident)
                        })
                        .expect("parse id macro invocation");
                    out.insert(
                        ident.to_string(),
                        TypeDef {
                            wire: true,
                            generics: Vec::new(),
                            kind: TypeKind::OpaqueString,
                        },
                    );
                    continue;
                }
                if !item_macro.mac.path.is_ident("wire_tokens") {
                    continue;
                }
                let (name, tokens) = item_macro
                    .mac
                    .parse_body_with(|input: syn::parse::ParseStream| {
                        let name: syn::Ident = input.parse()?;
                        let content;
                        syn::braced!(content in input);
                        let mut tokens = Vec::new();
                        while !content.is_empty() {
                            let variant: syn::Ident = content.parse()?;
                            content.parse::<Token![=>]>()?;
                            let token: syn::LitStr = content.parse()?;
                            tokens.push((variant.to_string(), token.value()));
                            if content.peek(Token![,]) {
                                content.parse::<Token![,]>()?;
                            }
                        }
                        Ok((name, tokens))
                    })
                    .expect("parse wire_tokens macro");
                let name = name.to_string();
                match out.get_mut(&name) {
                    Some(TypeDef {
                        kind:
                            TypeKind::Enum {
                                container,
                                variants,
                            },
                        ..
                    }) => {
                        let derived: BTreeMap<String, String> = variants
                            .iter()
                            .map(|variant| {
                                (variant.name.clone(), wire_variant_name(variant, container))
                            })
                            .collect();
                        let macro_tokens: BTreeMap<String, String> =
                            tokens.iter().cloned().collect();
                        if derived != macro_tokens {
                            problems.push(format!(
                                "{name}: wire_tokens! values {macro_tokens:?} disagree with serde variant names {derived:?}"
                            ));
                        }
                    }
                    Some(_) => {}
                    None => {
                        out.insert(
                            name,
                            TypeDef {
                                wire: true,
                                generics: Vec::new(),
                                kind: TypeKind::TokenEnum(
                                    tokens.into_iter().map(|(_, token)| token).collect(),
                                ),
                            },
                        );
                    }
                }
            }
            _ => {}
        }
    }
}

fn is_public(vis: &Visibility) -> bool {
    matches!(vis, Visibility::Public(_))
}

struct TypeDef {
    wire: bool,
    generics: Vec<(String, Option<WireType>)>,
    kind: TypeKind,
}

enum TypeKind {
    Struct {
        container: ContainerAttrs,
        fields: Vec<FieldDef>,
    },
    Enum {
        container: ContainerAttrs,
        variants: Vec<VariantDef>,
    },
    TokenEnum(Vec<String>),
    OpaqueString,
}

struct FieldDef {
    name: String,
    attrs: FieldAttrs,
    ty: WireType,
}

struct VariantDef {
    name: String,
    attrs: VariantAttrs,
    fields: VariantFields,
}

enum VariantFields {
    Unit,
    Tuple(Vec<WireType>),
    Struct(Vec<FieldDef>),
}

#[derive(Debug, Clone, Default)]
struct ContainerAttrs {
    rename_all: Option<String>,
    rename_all_fields: Option<String>,
    tag: Option<String>,
    content: Option<String>,
    untagged: bool,
}

#[derive(Debug, Clone, Default)]
struct FieldAttrs {
    rename: Option<String>,
    default: bool,
    skip: bool,
    skip_serializing: bool,
    skip_deserializing: bool,
    flatten: bool,
    skip_serializing_if: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct VariantAttrs {
    rename: Option<String>,
    rename_all: Option<String>,
    skip: bool,
}

fn derives(attrs: &[Attribute]) -> (bool, bool) {
    let mut serialize = false;
    let mut deserialize = false;
    for attr in attrs {
        if !attr.path().is_ident("derive") {
            continue;
        }
        let Meta::List(list) = &attr.meta else {
            continue;
        };
        let Ok(paths) = list.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
        else {
            continue;
        };
        for path in paths {
            match path
                .segments
                .last()
                .map(|segment| segment.ident.to_string())
            {
                Some(name) if name == "Serialize" => serialize = true,
                Some(name) if name == "Deserialize" => deserialize = true,
                _ => {}
            }
        }
    }
    (serialize, deserialize)
}

fn serde_entries(attrs: &[Attribute]) -> Vec<Meta> {
    let mut entries = Vec::new();
    for attr in attrs {
        if !attr.path().is_ident("serde") {
            continue;
        }
        let Meta::List(list) = &attr.meta else {
            continue;
        };
        let parsed = list
            .parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
            .expect("serde attribute items must be meta");
        entries.extend(parsed);
    }
    entries
}

fn lit_str(expr: &Expr) -> Option<String> {
    let Expr::Lit(expr) = expr else {
        return None;
    };
    let Lit::Str(value) = &expr.lit else {
        return None;
    };
    Some(value.value())
}

fn parse_container_attrs(attrs: &[Attribute]) -> ContainerAttrs {
    let mut out = ContainerAttrs::default();
    for meta in serde_entries(attrs) {
        match &meta {
            Meta::Path(path) if path.is_ident("untagged") => out.untagged = true,
            Meta::Path(path) if path.is_ident("transparent") => {}
            Meta::NameValue(nv) if nv.path.is_ident("rename_all") => {
                out.rename_all = lit_str(&nv.value);
            }
            Meta::NameValue(nv) if nv.path.is_ident("rename_all_fields") => {
                out.rename_all_fields = lit_str(&nv.value);
            }
            Meta::NameValue(nv) if nv.path.is_ident("tag") => {
                out.tag = lit_str(&nv.value);
            }
            Meta::NameValue(nv) if nv.path.is_ident("content") => {
                out.content = lit_str(&nv.value);
            }
            Meta::NameValue(nv) if nv.path.is_ident("rename") => {}
            Meta::List(list) if list.path.is_ident("bound") => {}
            _ => {}
        }
    }
    out
}

fn parse_field_attrs(attrs: &[Attribute]) -> FieldAttrs {
    let mut out = FieldAttrs::default();
    for meta in serde_entries(attrs) {
        match &meta {
            Meta::Path(path) => {
                if path.is_ident("default") {
                    out.default = true;
                } else if path.is_ident("skip") {
                    out.skip = true;
                } else if path.is_ident("skip_serializing") {
                    out.skip_serializing = true;
                } else if path.is_ident("skip_deserializing") {
                    out.skip_deserializing = true;
                } else if path.is_ident("flatten") {
                    out.flatten = true;
                }
            }
            Meta::NameValue(nv) => {
                if nv.path.is_ident("rename") {
                    out.rename = lit_str(&nv.value);
                } else if nv.path.is_ident("default") {
                    out.default = true;
                } else if nv.path.is_ident("skip_serializing_if") {
                    out.skip_serializing_if = lit_str(&nv.value);
                }
            }
            Meta::List(_) => {}
        }
    }
    out
}

fn parse_variant_attrs(attrs: &[Attribute]) -> VariantAttrs {
    let mut out = VariantAttrs::default();
    for meta in serde_entries(attrs) {
        match &meta {
            Meta::Path(path) if path.is_ident("skip") => out.skip = true,
            Meta::NameValue(nv) if nv.path.is_ident("rename") => {
                out.rename = lit_str(&nv.value);
            }
            Meta::NameValue(nv) if nv.path.is_ident("rename_all") => {
                out.rename_all = lit_str(&nv.value);
            }
            _ => {}
        }
    }
    out
}

fn generic_params(generics: &syn::Generics) -> Vec<(String, Option<WireType>)> {
    generics
        .params
        .iter()
        .filter_map(|param| match param {
            GenericParam::Type(param) => Some((
                param.ident.to_string(),
                param.default.as_ref().map(parse_type),
            )),
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
enum WireType {
    Optional(Box<WireType>),
    List(Box<WireType>),
    Map(Box<WireType>),
    String,
    Bool,
    Int,
    Float,
    Json,
    Named { name: String, args: Vec<WireType> },
    Tuple(Vec<WireType>),
    GenericString,
    Any,
    Unsupported,
}

fn parse_type(ty: &Type) -> WireType {
    match ty {
        Type::Reference(reference) => parse_type(&reference.elem),
        Type::Group(group) => parse_type(&group.elem),
        Type::Paren(paren) => parse_type(&paren.elem),
        Type::Slice(slice) => WireType::List(Box::new(parse_type(&slice.elem))),
        Type::Array(array) => WireType::List(Box::new(parse_type(&array.elem))),
        Type::Tuple(tuple) => WireType::Tuple(tuple.elems.iter().map(parse_type).collect()),
        Type::Path(type_path) => {
            let Some(segment) = type_path.path.segments.last() else {
                return WireType::Unsupported;
            };
            let name = segment.ident.to_string();
            let args = match &segment.arguments {
                PathArguments::AngleBracketed(bracketed) => bracketed
                    .args
                    .iter()
                    .filter_map(|arg| match arg {
                        GenericArgument::Type(ty) => Some(parse_type(ty)),
                        _ => None,
                    })
                    .collect::<Vec<_>>(),
                _ => Vec::new(),
            };
            match name.as_str() {
                "Option" => WireType::Optional(Box::new(
                    args.into_iter().next().unwrap_or(WireType::Unsupported),
                )),
                "Vec" | "VecDeque" | "BTreeSet" | "HashSet" => WireType::List(Box::new(
                    args.into_iter().next().unwrap_or(WireType::Unsupported),
                )),
                "Box" | "Rc" | "Arc" | "Cow" => {
                    args.into_iter().next().unwrap_or(WireType::Unsupported)
                }
                "String" | "str" => WireType::String,
                "bool" => WireType::Bool,
                "u8" | "u16" | "u32" | "u64" | "u128" | "usize" | "i8" | "i16" | "i32" | "i64"
                | "i128" | "isize" => WireType::Int,
                "f32" | "f64" => WireType::Float,
                "Value" => WireType::Json,
                "Map" | "BTreeMap" | "HashMap" => {
                    WireType::Map(Box::new(args.into_iter().nth(1).unwrap_or(WireType::Json)))
                }
                _ => WireType::Named { name, args },
            }
        }
        _ => WireType::Unsupported,
    }
}

fn apply_subst(ty: &WireType, subst: &BTreeMap<String, WireType>) -> WireType {
    match ty {
        WireType::Optional(inner) => WireType::Optional(Box::new(apply_subst(inner, subst))),
        WireType::List(inner) => WireType::List(Box::new(apply_subst(inner, subst))),
        WireType::Map(inner) => WireType::Map(Box::new(apply_subst(inner, subst))),
        WireType::Tuple(items) => {
            WireType::Tuple(items.iter().map(|item| apply_subst(item, subst)).collect())
        }
        WireType::Named { name, args } if args.is_empty() && subst.contains_key(name) => {
            subst[name].clone()
        }
        WireType::Named { name, args } => WireType::Named {
            name: name.clone(),
            args: args.iter().map(|arg| apply_subst(arg, subst)).collect(),
        },
        other => other.clone(),
    }
}

fn resolve_field_type(ty: &WireType, generic_names: &BTreeSet<String>) -> WireType {
    match ty {
        WireType::Optional(inner) => {
            WireType::Optional(Box::new(resolve_field_type(inner, generic_names)))
        }
        WireType::List(inner) => WireType::List(Box::new(resolve_field_type(inner, generic_names))),
        WireType::Map(inner) => WireType::Map(Box::new(resolve_field_type(inner, generic_names))),
        WireType::Tuple(items) => WireType::Tuple(
            items
                .iter()
                .map(|item| resolve_field_type(item, generic_names))
                .collect(),
        ),
        WireType::Named { name, args } if args.is_empty() && generic_names.contains(name) => {
            WireType::GenericString
        }
        WireType::Named { name, args } => WireType::Named {
            name: name.clone(),
            args: args
                .iter()
                .map(|arg| resolve_field_type(arg, generic_names))
                .collect(),
        },
        other => other.clone(),
    }
}

fn default_subst(def: &TypeDef) -> BTreeMap<String, WireType> {
    def.generics
        .iter()
        .filter_map(|(name, default)| default.clone().map(|default| (name.clone(), default)))
        .collect()
}

// ---------------------------------------------------------------------------
// Expected wire shapes from protocol definitions
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ExpectedObject {
    properties: BTreeMap<String, WireType>,
    input_required: BTreeSet<String>,
    output_required: BTreeSet<String>,
}

#[derive(Clone, Copy)]
struct WireCatalog<'a> {
    catalog: &'a Catalog,
    schema_names: &'a BTreeSet<String>,
}

fn expected_struct_object(
    types: WireCatalog<'_>,
    name: &str,
    flatten_covered: &mut BTreeSet<String>,
) -> Result<ExpectedObject, String> {
    let def = types
        .catalog
        .types
        .get(name)
        .ok_or_else(|| format!("protocol type `{name}` not found"))?;
    let TypeKind::Struct { container, fields } = &def.kind else {
        return Err(format!("protocol type `{name}` is not a struct"));
    };
    let subst = default_subst(def);
    let generic_names: BTreeSet<String> =
        def.generics.iter().map(|(name, _)| name.clone()).collect();
    let mut out = ExpectedObject::default();
    for field in fields {
        expand_field(
            types,
            field,
            container,
            &subst,
            &generic_names,
            &mut out,
            flatten_covered,
        )?;
    }
    Ok(out)
}

fn expand_field(
    types: WireCatalog<'_>,
    field: &FieldDef,
    container: &ContainerAttrs,
    subst: &BTreeMap<String, WireType>,
    generic_names: &BTreeSet<String>,
    out: &mut ExpectedObject,
    flatten_covered: &mut BTreeSet<String>,
) -> Result<(), String> {
    if field.attrs.skip {
        return Ok(());
    }
    if field.attrs.flatten {
        let ty = apply_subst(&field.ty, subst);
        let WireType::Named { name, args } = ty else {
            return Err(format!(
                "flattened field `{}` has unsupported type {ty:?}",
                field.name
            ));
        };
        let target = types
            .catalog
            .types
            .get(&name)
            .ok_or_else(|| format!("flattened type `{name}` not in protocol catalog"))?;
        if !types.schema_names.contains(&name) {
            flatten_covered.insert(name.clone());
        }
        let mut target_subst = default_subst(target);
        for ((param, _), arg) in target.generics.iter().zip(args.iter()) {
            target_subst.insert(param.clone(), arg.clone());
        }
        let target_generics: BTreeSet<String> = target
            .generics
            .iter()
            .map(|(param, _)| param.clone())
            .collect();
        match &target.kind {
            TypeKind::Struct {
                container: target_container,
                fields,
            } => {
                for inner in fields {
                    expand_field(
                        types,
                        inner,
                        target_container,
                        &target_subst,
                        &target_generics,
                        out,
                        flatten_covered,
                    )?;
                }
            }
            TypeKind::Enum {
                container: target_container,
                variants,
            } => {
                let tag = target_container
                    .tag
                    .as_deref()
                    .ok_or_else(|| format!("flattened enum `{name}` has no serde tag"))?;
                out.properties.insert(tag.to_owned(), WireType::String);
                out.input_required.insert(tag.to_owned());
                out.output_required.insert(tag.to_owned());
                if let Some(content) = &target_container.content {
                    let has_unit = variants
                        .iter()
                        .any(|variant| matches!(variant.fields, VariantFields::Unit));
                    out.properties.insert(content.clone(), WireType::Any);
                    if !has_unit {
                        out.input_required.insert(content.clone());
                        out.output_required.insert(content.clone());
                    }
                } else {
                    let mut all_fields: Vec<BTreeSet<String>> = Vec::new();
                    for variant in variants {
                        let VariantFields::Struct(fields) = &variant.fields else {
                            continue;
                        };
                        let rename_all = variant
                            .attrs
                            .rename_all
                            .as_deref()
                            .or(target_container.rename_all_fields.as_deref());
                        let mut names = BTreeSet::new();
                        for variant_field in fields {
                            let wire_name = wire_field_name(
                                &variant_field.name,
                                &variant_field.attrs,
                                rename_all,
                            );
                            out.properties
                                .entry(wire_name.clone())
                                .or_insert(WireType::Any);
                            names.insert(wire_name);
                        }
                        all_fields.push(names);
                    }
                    if let Some(first) = all_fields.first() {
                        for name in first {
                            if all_fields.iter().all(|names| names.contains(name)) {
                                out.input_required.insert(name.clone());
                                out.output_required.insert(name.clone());
                            }
                        }
                    }
                }
            }
            TypeKind::TokenEnum(_) | TypeKind::OpaqueString => {
                return Err(format!("flattened type `{name}` is not a struct or enum"));
            }
        }
        return Ok(());
    }

    let wire_name = wire_field_name(&field.name, &field.attrs, container.rename_all.as_deref());
    let ty = resolve_field_type(&field.ty, generic_names);
    let is_optional = matches!(ty, WireType::Optional(_));
    out.properties.insert(wire_name.clone(), ty);
    if !field.attrs.skip_deserializing && !is_optional && !field.attrs.default {
        out.input_required.insert(wire_name.clone());
    }
    if !field.attrs.skip_serializing && field.attrs.skip_serializing_if.is_none() {
        out.output_required.insert(wire_name);
    }
    Ok(())
}

fn wire_field_name(field: &str, attrs: &FieldAttrs, rule_opt: Option<&str>) -> String {
    if let Some(rename) = &attrs.rename {
        return rename.clone();
    }
    match rule_opt {
        Some(rule) => rename_all(rule, field),
        None => field.to_owned(),
    }
}

fn wire_variant_name(variant: &VariantDef, container: &ContainerAttrs) -> String {
    if let Some(rename) = &variant.attrs.rename {
        return rename.clone();
    }
    match container.rename_all.as_deref() {
        Some(rule) => rename_all(rule, &variant.name),
        None => variant.name.clone(),
    }
}

fn rename_all(rule: &str, ident: &str) -> String {
    match rule {
        "camelCase" => {
            let mut out = String::new();
            for (index, part) in ident.split('_').enumerate() {
                if index == 0 {
                    let mut chars = part.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_lowercase());
                        out.push_str(chars.as_str());
                    }
                } else {
                    let mut chars = part.chars();
                    if let Some(first) = chars.next() {
                        out.extend(first.to_uppercase());
                        out.push_str(chars.as_str());
                    }
                }
            }
            out
        }
        "snake_case" => {
            let mut out = String::new();
            for (index, ch) in ident.chars().enumerate() {
                if ch.is_uppercase() {
                    if index != 0 {
                        out.push('_');
                    }
                    out.extend(ch.to_lowercase());
                } else {
                    out.push(ch);
                }
            }
            out
        }
        "kebab-case" => rename_all("snake_case", ident).replace('_', "-"),
        "lowercase" => ident.to_lowercase(),
        "SCREAMING_SNAKE_CASE" => rename_all("snake_case", ident).to_uppercase(),
        "PascalCase" => ident
            .split('_')
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => {
                        let mut out = first.to_uppercase().to_string();
                        out.push_str(chars.as_str());
                        out
                    }
                    None => String::new(),
                }
            })
            .collect(),
        _ => ident.to_owned(),
    }
}

// ---------------------------------------------------------------------------
// Schema view over the generated OpenAPI document
// ---------------------------------------------------------------------------

struct SchemaView<'a> {
    schemas: &'a serde_json::Map<String, Value>,
}

#[derive(Clone, Default)]
struct EffObject {
    properties: BTreeMap<String, Value>,
    required: BTreeSet<String>,
}

impl EffObject {
    fn merge(&mut self, other: EffObject) {
        for (name, schema) in other.properties {
            self.properties.entry(name).or_insert(schema);
        }
        self.required.extend(other.required);
    }

    fn intersect(&mut self, other: &EffObject) {
        self.properties
            .retain(|name, _| other.properties.contains_key(name));
        self.required.retain(|name| other.required.contains(name));
    }
}

impl<'a> SchemaView<'a> {
    fn ref_name<'b>(&self, schema: &'b Value) -> Option<&'b str> {
        schema
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/components/schemas/"))
    }

    fn resolve(&self, mut schema: &'a Value) -> &'a Value {
        for _ in 0..16 {
            let Some(name) = self.ref_name(schema) else {
                return schema;
            };
            match self.schemas.get(name) {
                Some(next) => schema = next,
                None => return schema,
            }
        }
        schema
    }

    fn alternatives(&self, schema: &'a Value) -> Vec<&'a Value> {
        if let Some(list) = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(Value::as_array)
        {
            let mut out = Vec::new();
            for branch in list {
                if is_null_schema(branch) {
                    continue;
                }
                if branch.get("oneOf").is_some() || branch.get("anyOf").is_some() {
                    out.extend(self.alternatives(branch));
                } else {
                    out.push(branch);
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
        vec![schema]
    }

    fn eff_object(&self, schema: &'a Value) -> Result<EffObject, String> {
        let mut visiting = BTreeSet::new();
        self.eff_object_inner(schema, &mut visiting)
    }

    fn eff_object_inner(
        &self,
        schema: &'a Value,
        visiting: &mut BTreeSet<String>,
    ) -> Result<EffObject, String> {
        if let Some(name) = self.ref_name(schema) {
            if !visiting.insert(name.to_owned()) {
                return Err(format!("recursive schema reference `{name}`"));
            }
            let target = self
                .schemas
                .get(name)
                .ok_or_else(|| format!("unresolved schema reference `{name}`"))?;
            let result = self.eff_object_inner(target, visiting);
            visiting.remove(name);
            return result;
        }

        let mut out = EffObject::default();
        if let Some(all_of) = schema.get("allOf").and_then(Value::as_array) {
            for part in all_of {
                out.merge(self.eff_object_inner(part, visiting)?);
            }
        }
        if let Some(one_of) = schema
            .get("oneOf")
            .or_else(|| schema.get("anyOf"))
            .and_then(Value::as_array)
        {
            let mut branches = Vec::new();
            for branch in one_of {
                if is_null_schema(branch) {
                    continue;
                }
                branches.push(self.eff_object_inner(branch, visiting)?);
            }
            if let Some(first) = branches.first() {
                let mut shared = first.clone();
                for branch in &branches[1..] {
                    shared.intersect(branch);
                }
                out.merge(shared);
            }
        }
        if let Some(properties) = schema.get("properties").and_then(Value::as_object) {
            for (name, property) in properties {
                out.properties.insert(name.clone(), property.clone());
            }
        }
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for name in required {
                if let Some(name) = name.as_str() {
                    out.required.insert(name.to_owned());
                }
            }
        }
        Ok(out)
    }

    fn type_contains(&self, schema: &Value, want: &str) -> bool {
        match schema.get("type") {
            Some(Value::String(kind)) => kind == want,
            Some(Value::Array(kinds)) => kinds.iter().any(|kind| kind.as_str() == Some(want)),
            _ => false,
        }
    }

    fn is_string_like(&self, schema: &'a Value) -> bool {
        self.alternatives(schema).into_iter().any(|alt| {
            let resolved = self.resolve(alt);
            self.type_contains(resolved, "string")
                || resolved.get("const").is_some_and(Value::is_string)
                || resolved
                    .get("enum")
                    .and_then(Value::as_array)
                    .is_some_and(|values| !values.is_empty() && values.iter().all(Value::is_string))
        })
    }

    fn matches_ref(&self, schema: &'a Value, wanted: &str) -> bool {
        self.alternatives(schema).into_iter().any(|alt| {
            if self.ref_name(alt) == Some(wanted) {
                return true;
            }
            for key in ["allOf", "oneOf", "anyOf"] {
                if let Some(parts) = alt.get(key).and_then(Value::as_array) {
                    if parts.iter().any(|part| self.ref_name(part) == Some(wanted)) {
                        return true;
                    }
                }
            }
            false
        })
    }

    fn is_boolean(&self, schema: &'a Value) -> bool {
        self.alternatives(schema).into_iter().any(|alt| {
            let resolved = self.resolve(alt);
            self.type_contains(resolved, "boolean")
                || resolved.get("const").is_some_and(Value::is_boolean)
        })
    }

    fn is_integer(&self, schema: &'a Value) -> bool {
        self.alternatives(schema).into_iter().any(|alt| {
            let resolved = self.resolve(alt);
            self.type_contains(resolved, "integer")
        })
    }

    fn is_number(&self, schema: &'a Value) -> bool {
        self.alternatives(schema).into_iter().any(|alt| {
            let resolved = self.resolve(alt);
            self.type_contains(resolved, "number") || self.type_contains(resolved, "integer")
        })
    }

    fn schema_is_unconstrained(&self, schema: &'a Value) -> bool {
        self.alternatives(schema).into_iter().all(|alt| {
            let resolved = self.resolve(alt);
            resolved.get("type").is_none()
                && resolved.get("enum").is_none()
                && resolved.get("const").is_none()
                && resolved.get("$ref").is_none()
                && resolved.get("allOf").is_none()
                && resolved.get("oneOf").is_none()
                && resolved.get("anyOf").is_none()
        })
    }

    fn const_or_single_enum(&self, schema: &'a Value) -> Option<&'a Value> {
        self.alternatives(schema).into_iter().find_map(|alt| {
            let resolved = self.resolve(alt);
            if let Some(value) = resolved.get("const") {
                return Some(value);
            }
            let values = resolved.get("enum").and_then(Value::as_array)?;
            if values.len() == 1 {
                values.first()
            } else {
                None
            }
        })
    }

    fn check_type(&self, ty: &WireType, schema: &'a Value, path: &str) -> Result<(), String> {
        match ty {
            WireType::Optional(inner) => self.check_type(inner, schema, path),
            WireType::Any => Ok(()),
            WireType::GenericString => {
                if self.is_string_like(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected string-like schema for generic identifier, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::Named { name, .. } => {
                if name == "TaskReference" || name == "ExecutionRef" {
                    if self.is_string_like(schema) {
                        return Ok(());
                    }
                    return Err(format!("{path}: expected string-like schema for `{name}`"));
                }
                if self.matches_ref(schema, name) {
                    return Ok(());
                }
                Err(format!(
                    "{path}: expected $ref to component `{name}`, got {}",
                    compact(schema)
                ))
            }
            WireType::String => {
                if self.is_string_like(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected string schema, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::Bool => {
                if self.is_boolean(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected boolean schema, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::Int => {
                if self.is_integer(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected integer schema, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::Float => {
                if self.is_number(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected number schema, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::Json => {
                if self.schema_is_unconstrained(schema) {
                    Ok(())
                } else {
                    Err(format!(
                        "{path}: expected unconstrained JSON schema, got {}",
                        compact(schema)
                    ))
                }
            }
            WireType::List(item) => {
                for alt in self.alternatives(schema) {
                    let resolved = self.resolve(alt);
                    if self.type_contains(resolved, "array") {
                        let Some(items) = resolved.get("items") else {
                            return Err(format!("{path}: array schema has no `items`"));
                        };
                        return self.check_type(item, items, &format!("{path}[]"));
                    }
                }
                Err(format!(
                    "{path}: expected array schema, got {}",
                    compact(schema)
                ))
            }
            WireType::Map(value) => {
                for alt in self.alternatives(schema) {
                    let resolved = self.resolve(alt);
                    if self.type_contains(resolved, "object") {
                        if let Some(additional) = resolved.get("additionalProperties") {
                            if additional.is_object() {
                                self.check_type(value, additional, &format!("{path}.*"))?;
                            }
                        }
                        return Ok(());
                    }
                }
                Err(format!(
                    "{path}: expected object map schema, got {}",
                    compact(schema)
                ))
            }
            WireType::Tuple(_) | WireType::Unsupported => {
                Err(format!("{path}: unsupported Rust wire type {ty:?}"))
            }
        }
    }
}

fn is_null_schema(schema: &Value) -> bool {
    match schema.get("type") {
        Some(Value::String(kind)) => kind == "null",
        Some(Value::Array(kinds)) => {
            !kinds.is_empty() && kinds.iter().all(|kind| kind.as_str() == Some("null"))
        }
        _ => schema.get("const").is_some_and(Value::is_null),
    }
}

fn compact(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_else(|_| "<unprintable>".to_owned());
    if text.len() > 160 {
        format!("{}…", &text[..160])
    } else {
        text
    }
}

// ---------------------------------------------------------------------------
// Schema checks
// ---------------------------------------------------------------------------

fn check_struct(
    catalog: &Catalog,
    view: &SchemaView<'_>,
    name: &str,
    schema: &Value,
    direction: Direction,
    flatten_covered: &mut BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    let schema_names: BTreeSet<String> = view.schemas.keys().cloned().collect();
    let types = WireCatalog {
        catalog,
        schema_names: &schema_names,
    };
    let expected = expected_struct_object(types, name, flatten_covered)?;
    let actual = view.eff_object(schema)?;
    let actual_names: BTreeSet<String> = actual.properties.keys().cloned().collect();
    let expected_names: BTreeSet<String> = expected.properties.keys().cloned().collect();
    if actual_names != expected_names {
        return Err(format!(
            "property drift: missing {:?}, unexpected {:?}",
            expected_names.difference(&actual_names).collect::<Vec<_>>(),
            actual_names.difference(&expected_names).collect::<Vec<_>>()
        ));
    }
    let candidates = required_candidates(name, direction, &expected);
    if !candidates.contains(&actual.required) {
        let mut messages = Vec::new();
        for candidate in &candidates {
            messages.push(format!(
                "missing {:?}, unexpected {:?}",
                candidate.difference(&actual.required).collect::<Vec<_>>(),
                actual.required.difference(candidate).collect::<Vec<_>>()
            ));
        }
        return Err(format!(
            "required drift (actual {:?}; expected one of [{}])",
            actual.required,
            messages.join(" | ")
        ));
    }
    for (field, ty) in &expected.properties {
        let schema = actual
            .properties
            .get(field)
            .ok_or_else(|| format!("missing property `{field}`"))?;
        view.check_type(ty, schema, field)
            .map_err(|message| format!("field `{field}`: {message}"))?;
    }
    Ok(BTreeSet::new())
}

fn required_candidates(
    name: &str,
    direction: Direction,
    expected: &ExpectedObject,
) -> Vec<BTreeSet<String>> {
    let extras = validation_required(name);
    let mut input = expected.input_required.clone();
    input.extend(extras.iter().cloned());
    let output = expected.output_required.clone();
    match direction {
        Direction::Input => vec![input],
        Direction::Output => vec![output],
        Direction::Both => vec![input, output],
    }
}

fn validation_required(name: &str) -> BTreeSet<String> {
    VALIDATION_REQUIRED_FIELDS
        .iter()
        .filter(|(schema, _, _)| *schema == name)
        .flat_map(|(_, fields, _)| fields.iter().map(|field| (*field).to_owned()))
        .collect()
}

fn check_string_pattern(
    view: &SchemaView<'_>,
    name: &str,
    schema: &Value,
    require_pattern: bool,
) -> Result<(), String> {
    if !view.is_string_like(schema) {
        return Err(format!("expected a string schema, got {}", compact(schema)));
    }
    if require_pattern {
        let resolved = view.resolve(schema);
        let pattern = resolved
            .get("pattern")
            .and_then(Value::as_str)
            .unwrap_or("");
        if pattern.is_empty() {
            return Err("identifier schema must declare a non-empty `pattern`".to_owned());
        }
    }
    // Keep the name referenced so future diagnostics can report which identifier failed.
    let _ = name;
    Ok(())
}

fn check_enum(
    catalog: &Catalog,
    view: &SchemaView<'_>,
    name: &str,
    schema: &Value,
    direction: Direction,
) -> Result<BTreeSet<String>, String> {
    let def = catalog
        .types
        .get(name)
        .ok_or_else(|| format!("protocol type `{name}` not found"))?;
    if let TypeKind::TokenEnum(tokens) = &def.kind {
        let resolved = view.resolve(schema);
        if !view.type_contains(resolved, "string") {
            return Err(format!(
                "token enum must be a string schema, got {}",
                compact(schema)
            ));
        }
        let actual: Vec<String> = resolved
            .get("enum")
            .and_then(Value::as_array)
            .ok_or_else(|| "token enum schema is missing `enum`".to_owned())?
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "token enum values must be strings".to_owned())
            })
            .collect::<Result<_, _>>()?;
        if &actual != tokens {
            return Err(format!(
                "token enum values drifted: expected {tokens:?}, got {actual:?}"
            ));
        }
        return Ok(BTreeSet::new());
    }
    let TypeKind::Enum {
        container,
        variants,
    } = &def.kind
    else {
        return Err("protocol type is not an enum".to_owned());
    };
    let mut covered = BTreeSet::new();
    if container.tag.is_none() && !container.untagged {
        let expected: Vec<String> = variants
            .iter()
            .map(|variant| wire_variant_name(variant, container))
            .collect();
        if variants
            .iter()
            .all(|variant| matches!(variant.fields, VariantFields::Unit))
        {
            let resolved = view.resolve(schema);
            if !view.type_contains(resolved, "string") {
                return Err(format!(
                    "unit enum must be a string schema, got {}",
                    compact(schema)
                ));
            }
            let actual: Vec<String> = resolved
                .get("enum")
                .and_then(Value::as_array)
                .ok_or_else(|| "unit enum schema is missing `enum`".to_owned())?
                .iter()
                .map(|value| {
                    value
                        .as_str()
                        .map(str::to_owned)
                        .ok_or_else(|| "unit enum values must be strings".to_owned())
                })
                .collect::<Result<_, _>>()?;
            if actual != expected {
                return Err(format!(
                    "enum values drifted: expected {expected:?}, got {actual:?}"
                ));
            }
            return Ok(covered);
        }
        return check_external_enum(view, container, variants, schema, direction);
    }

    if container.untagged {
        return check_untagged_enum(view, container, variants, schema, direction);
    }

    // Internally or adjacently tagged enum: a discriminated oneOf of variant schemas.
    let tag = container.tag.as_deref().expect("tagged enum has tag");
    let discriminator = schema
        .get("discriminator")
        .and_then(Value::as_object)
        .ok_or_else(|| "tagged enum schema is missing `discriminator`".to_owned())?;
    let property_name = discriminator
        .get("propertyName")
        .and_then(Value::as_str)
        .ok_or_else(|| "discriminator is missing `propertyName`".to_owned())?;
    if property_name != tag {
        return Err(format!(
            "discriminator property `{property_name}` does not match serde tag `{tag}`"
        ));
    }
    let mapping = discriminator
        .get("mapping")
        .and_then(Value::as_object)
        .ok_or_else(|| "discriminator is missing `mapping`".to_owned())?;
    let expected_values: BTreeSet<String> = variants
        .iter()
        .map(|variant| wire_variant_name(variant, container))
        .collect();
    let actual_values: BTreeSet<String> = mapping.keys().cloned().collect();
    if expected_values != actual_values {
        return Err(format!(
            "discriminator values drifted: missing {:?}, unexpected {:?}",
            expected_values
                .difference(&actual_values)
                .collect::<Vec<_>>(),
            actual_values
                .difference(&expected_values)
                .collect::<Vec<_>>()
        ));
    }
    let one_of: Vec<&str> = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .ok_or_else(|| "tagged enum schema is missing `oneOf`".to_owned())?
        .iter()
        .map(|branch| {
            view.ref_name(branch)
                .ok_or_else(|| "tagged enum `oneOf` entries must be $ref".to_owned())
        })
        .collect::<Result<_, _>>()?;
    let mut mapped_refs = BTreeSet::new();
    for (value, reference) in mapping {
        let mapped = reference
            .as_str()
            .and_then(|reference| reference.strip_prefix("#/components/schemas/"))
            .ok_or_else(|| format!("mapping for `{value}` is not a component schema reference"))?;
        mapped_refs.insert(mapped.to_owned());
    }
    let one_of_set: BTreeSet<String> = one_of.iter().map(|name| (*name).to_owned()).collect();
    if one_of_set != mapped_refs {
        return Err(format!(
            "discriminator mapping refs {:?} do not match oneOf refs {:?}",
            mapped_refs, one_of_set
        ));
    }

    for variant in variants {
        let value = wire_variant_name(variant, container);
        let mapped = mapping
            .get(&value)
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix("#/components/schemas/"))
            .ok_or_else(|| format!("missing discriminator mapping for `{value}`"))?;
        let variant_schema = view
            .schemas
            .get(mapped)
            .ok_or_else(|| format!("mapped variant schema `{mapped}` not found"))?;
        let actual = view.eff_object(variant_schema)?;
        let mut expected = ExpectedObject::default();
        expected.properties.insert(tag.to_owned(), WireType::String);
        expected.input_required.insert(tag.to_owned());
        expected.output_required.insert(tag.to_owned());

        if let Some(content) = &container.content {
            let VariantFields::Tuple(items) = &variant.fields else {
                return Err(format!(
                    "adjacently tagged variant `{value}` must be a newtype variant"
                ));
            };
            let [inner] = items.as_slice() else {
                return Err(format!(
                    "adjacently tagged variant `{value}` must wrap exactly one type"
                ));
            };
            expected.properties.insert(content.clone(), inner.clone());
            expected.input_required.insert(content.clone());
            expected.output_required.insert(content.clone());
        } else if let VariantFields::Struct(fields) = &variant.fields {
            let rename_all = variant
                .attrs
                .rename_all
                .as_deref()
                .or(container.rename_all_fields.as_deref());
            for field in fields {
                if field.attrs.skip {
                    continue;
                }
                let wire_name = wire_field_name(&field.name, &field.attrs, rename_all);
                let is_optional = matches!(field.ty, WireType::Optional(_));
                expected
                    .properties
                    .insert(wire_name.clone(), field.ty.clone());
                if !field.attrs.skip_deserializing && !is_optional && !field.attrs.default {
                    expected.input_required.insert(wire_name.clone());
                }
                if !field.attrs.skip_serializing && field.attrs.skip_serializing_if.is_none() {
                    expected.output_required.insert(wire_name);
                }
            }
        } else if !matches!(variant.fields, VariantFields::Unit) {
            return Err(format!(
                "internally tagged variant `{value}` has unsupported tuple fields"
            ));
        }

        let actual_names: BTreeSet<String> = actual.properties.keys().cloned().collect();
        let expected_names: BTreeSet<String> = expected.properties.keys().cloned().collect();
        if actual_names != expected_names {
            return Err(format!(
                "variant `{value}` property drift: missing {:?}, unexpected {:?}",
                expected_names.difference(&actual_names).collect::<Vec<_>>(),
                actual_names.difference(&expected_names).collect::<Vec<_>>()
            ));
        }
        let mut candidates = vec![expected.input_required.clone()];
        if direction == Direction::Output || direction == Direction::Both {
            candidates.push(expected.output_required.clone());
        }
        if !candidates.contains(&actual.required) {
            return Err(format!(
                "variant `{value}` required drift: actual {:?}, expected one of {:?}",
                actual.required, candidates
            ));
        }
        let tag_schema = actual
            .properties
            .get(tag)
            .ok_or_else(|| format!("variant `{value}` is missing tag property `{tag}`"))?;
        match view.const_or_single_enum(tag_schema) {
            Some(Value::String(actual_value)) if actual_value == &value => {}
            other => {
                return Err(format!(
                    "variant `{value}` tag `{tag}` must be const `{value}`, got {:?}",
                    other
                ))
            }
        }
        for (field, ty) in &expected.properties {
            if field == tag {
                continue;
            }
            let schema = &actual.properties[field];
            view.check_type(ty, schema, &format!("{mapped}.{field}"))
                .map_err(|message| format!("variant `{value}`: {message}"))?;
        }
        covered.insert(mapped.to_owned());
    }
    Ok(covered)
}

fn check_external_enum(
    view: &SchemaView<'_>,
    container: &ContainerAttrs,
    variants: &[VariantDef],
    schema: &Value,
    _direction: Direction,
) -> Result<BTreeSet<String>, String> {
    let one_of = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .ok_or_else(|| "externally tagged enum must use `oneOf` variant schemas".to_owned())?;
    let mut by_value: BTreeMap<String, String> = BTreeMap::new();
    for branch in one_of {
        let mapped = view
            .ref_name(branch)
            .ok_or_else(|| "externally tagged enum `oneOf` entries must be $ref".to_owned())?;
        let variant_schema = view
            .schemas
            .get(mapped)
            .ok_or_else(|| format!("mapped variant schema `{mapped}` not found"))?;
        let actual = view.eff_object(variant_schema)?;
        if actual.properties.len() != 1 || actual.required.len() != 1 {
            return Err(format!(
                "externally tagged variant schema `{mapped}` must have exactly one required property"
            ));
        }
        let (key, property) = actual.properties.iter().next().expect("one property");
        if !actual.required.contains(key) {
            return Err(format!(
                "externally tagged variant schema `{mapped}` must require `{key}`"
            ));
        }
        if by_value.insert(key.clone(), mapped.to_owned()).is_some() {
            return Err(format!("duplicate externally tagged variant key `{key}`"));
        }
        let variant = variants
            .iter()
            .find(|variant| wire_variant_name(variant, container) == *key)
            .ok_or_else(|| format!("unknown externally tagged variant key `{key}`"))?;
        if let VariantFields::Tuple(items) = &variant.fields {
            if items.len() == 1 {
                view.check_type(&items[0], property, &format!("{mapped}.{key}"))
                    .map_err(|message| format!("variant `{key}`: {message}"))?;
            }
        }
    }
    let expected: BTreeSet<String> = variants
        .iter()
        .map(|variant| wire_variant_name(variant, container))
        .collect();
    let actual: BTreeSet<String> = by_value.keys().cloned().collect();
    if expected != actual {
        return Err(format!(
            "externally tagged variant keys drifted: expected {expected:?}, got {actual:?}"
        ));
    }
    Ok(by_value.values().cloned().collect())
}

fn check_untagged_enum(
    view: &SchemaView<'_>,
    container: &ContainerAttrs,
    variants: &[VariantDef],
    schema: &Value,
    direction: Direction,
) -> Result<BTreeSet<String>, String> {
    let one_of = schema
        .get("oneOf")
        .and_then(Value::as_array)
        .ok_or_else(|| "untagged enum must use `oneOf`".to_owned())?;
    let mut branches = Vec::new();
    for branch in one_of {
        branches.push(view.eff_object(branch)?);
    }
    let mut used = vec![false; branches.len()];
    for variant in variants {
        let VariantFields::Struct(fields) = &variant.fields else {
            return Err(format!(
                "untagged variant `{}` must be a struct variant",
                variant.name
            ));
        };
        let rename_all = variant
            .attrs
            .rename_all
            .as_deref()
            .or(container.rename_all_fields.as_deref());
        let mut expected = ExpectedObject::default();
        for field in fields {
            if field.attrs.skip {
                continue;
            }
            let wire_name = wire_field_name(&field.name, &field.attrs, rename_all);
            let is_optional = matches!(field.ty, WireType::Optional(_));
            expected
                .properties
                .insert(wire_name.clone(), field.ty.clone());
            if !field.attrs.skip_deserializing && !is_optional && !field.attrs.default {
                expected.input_required.insert(wire_name.clone());
            }
            if !field.attrs.skip_serializing && field.attrs.skip_serializing_if.is_none() {
                expected.output_required.insert(wire_name);
            }
        }
        let expected_names: BTreeSet<String> = expected.properties.keys().cloned().collect();
        let mut required_candidates = vec![expected.input_required.clone()];
        if direction == Direction::Output || direction == Direction::Both {
            required_candidates.push(expected.output_required.clone());
        }
        let matched = branches.iter().enumerate().find(|(index, branch)| {
            !used[*index]
                && branch.properties.keys().cloned().collect::<BTreeSet<_>>() == expected_names
                && required_candidates.contains(&branch.required)
        });
        let Some((index, branch)) = matched else {
            return Err(format!(
                "untagged variant `{}` matches no oneOf branch",
                variant.name
            ));
        };
        used[index] = true;
        for (field, ty) in &expected.properties {
            view.check_type(
                ty,
                &branch.properties[field],
                &format!("{}[{field}]", variant.name),
            )
            .map_err(|message| format!("untagged variant `{}`: {message}", variant.name))?;
        }
    }
    if used.iter().any(|used| !used) {
        return Err("untagged enum has an unclaimed oneOf branch".to_owned());
    }
    Ok(BTreeSet::new())
}

// ---------------------------------------------------------------------------
// API-surface reachability
// ---------------------------------------------------------------------------

fn reachability(document: &Value) -> (BTreeSet<String>, BTreeSet<String>) {
    let mut request = BTreeSet::new();
    let mut response = BTreeSet::new();
    let Some(paths) = document.get("paths").and_then(Value::as_object) else {
        return (request, response);
    };
    for item in paths.values() {
        let Some(item) = item.as_object() else {
            continue;
        };
        for operation in item.values() {
            if let Some(parameters) = operation.get("parameters") {
                collect_schema_refs(document, parameters, &mut request);
            }
            if let Some(body) = operation.get("requestBody") {
                collect_schema_refs(document, body, &mut request);
            }
            if let Some(responses) = operation.get("responses").and_then(Value::as_object) {
                for response_schema in responses.values() {
                    collect_schema_refs(document, response_schema, &mut response);
                }
            }
        }
    }
    (request, response)
}

fn collect_schema_refs(document: &Value, value: &Value, out: &mut BTreeSet<String>) {
    fn walk(
        document: &Value,
        value: &Value,
        out: &mut BTreeSet<String>,
        visiting: &mut BTreeSet<String>,
    ) {
        match value {
            Value::Object(entries) => {
                if let Some(reference) = entries.get("$ref").and_then(Value::as_str) {
                    if let Some(name) = reference.strip_prefix("#/components/schemas/") {
                        if out.insert(name.to_owned()) {
                            if let Some(component) =
                                document.pointer(&format!("/components/schemas/{name}"))
                            {
                                let mut next = visiting.clone();
                                if next.insert(name.to_owned()) {
                                    walk(document, component, out, &mut next);
                                }
                            }
                        }
                        return;
                    }
                    if let Some(pointer) = reference.strip_prefix('#') {
                        if let Some(target) = document.pointer(pointer) {
                            let mut next = visiting.clone();
                            if next.insert(reference.to_owned()) {
                                walk(document, target, out, &mut next);
                            }
                        }
                        return;
                    }
                }
                for (key, child) in entries {
                    if key == "responses" || key == "paths" || key == "components" {
                        continue;
                    }
                    walk(document, child, out, visiting);
                }
            }
            Value::Array(items) => {
                for item in items {
                    walk(document, item, out, visiting);
                }
            }
            _ => {}
        }
    }
    walk(document, value, out, &mut BTreeSet::new());
}
