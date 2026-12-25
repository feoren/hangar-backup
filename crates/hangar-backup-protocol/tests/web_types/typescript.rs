//! TypeScript for types that `serde` writes as JSON. It knows the attributes this crate uses, and
//! stops at every other one: a shape it does not understand must not become a wrong one.

use std::collections::{BTreeMap, BTreeSet};

use syn::punctuated::Punctuated;
use syn::{
    Attribute, Expr, Field, Fields, GenericArgument, Item, ItemEnum, ItemStruct, Lit, Meta,
    PathArguments, Token, Type,
};

pub struct Module {
    name: String,
    items: Vec<Item>,
}

impl Module {
    pub fn read(name: String, source: &str) -> Self {
        let items = syn::parse_file(source).unwrap().items;
        Self { name, items }
    }

    /// The types that go over the wire, in the order of the source.
    fn types(&self) -> impl Iterator<Item = Declared<'_>> {
        self.items.iter().filter_map(|item| match item {
            Item::Struct(one) => {
                Declared::of(&one.attrs, one.ident.to_string(), Shape::Struct(one))
            }
            Item::Enum(one) => Declared::of(&one.attrs, one.ident.to_string(), Shape::Enum(one)),
            _ => None,
        })
    }
}

#[derive(Clone, Copy)]
enum Shape<'a> {
    Struct(&'a ItemStruct),
    Enum(&'a ItemEnum),
}

/// Who writes a type: it differs in what may be left out.
#[derive(Clone, Copy, PartialEq)]
enum Written {
    ByServer,
    ByWeb,
}

struct Declared<'a> {
    name: String,
    shape: Shape<'a>,
    written: Written,
}

impl<'a> Declared<'a> {
    fn of(attrs: &[Attribute], name: String, shape: Shape<'a>) -> Option<Self> {
        let derives: Vec<String> = attrs
            .iter()
            .filter(|attr| attr.path().is_ident("derive"))
            .flat_map(|attr| {
                attr.parse_args_with(Punctuated::<syn::Path, Token![,]>::parse_terminated)
                    .unwrap()
            })
            .map(|path| last(&path))
            .collect();
        let has = |name: &str| derives.iter().any(|derive| derive == name);
        if !has("Serialize") && !has("Deserialize") {
            return None;
        }
        let written = match has("Serialize") && !name.ends_with("Request") {
            true => Written::ByServer,
            false => Written::ByWeb,
        };
        Some(Self {
            name,
            shape,
            written,
        })
    }
}

fn last(path: &syn::Path) -> String {
    path.segments.last().unwrap().ident.to_string()
}

/// `#[serde(...)]`: each name with its value, if it has one.
fn serde(attrs: &[Attribute]) -> BTreeMap<String, Option<String>> {
    let metas = attrs
        .iter()
        .filter(|attr| attr.path().is_ident("serde"))
        .flat_map(|attr| {
            attr.parse_args_with(Punctuated::<Meta, Token![,]>::parse_terminated)
                .unwrap()
        });
    metas
        .map(|meta| match meta {
            Meta::Path(path) => (last(&path), None),
            Meta::NameValue(pair) => match pair.value {
                Expr::Lit(syn::ExprLit {
                    lit: Lit::Str(text),
                    ..
                }) => (last(&pair.path), Some(text.value())),
                _ => panic!("a serde attribute without a text"),
            },
            Meta::List(list) => panic!("unknown: serde({}(...))", last(&list.path)),
        })
        .collect()
}

/// Takes the known ones out and stops at any other.
struct Attributes {
    left: BTreeMap<String, Option<String>>,
    of: String,
}

impl Attributes {
    fn new(attrs: &[Attribute], of: &str) -> Self {
        Self {
            left: serde(attrs),
            of: of.to_owned(),
        }
    }

    fn flag(&mut self, name: &str) -> bool {
        self.left.remove(name).is_some()
    }

    fn value(&mut self, name: &str) -> Option<String> {
        self.left.remove(name).flatten()
    }

    fn end(self) {
        assert!(
            self.left.is_empty(),
            "{}: the generator does not know {:?}",
            self.of,
            self.left
        );
    }
}

/// As `rename_all = "snake_case"` of serde does it.
fn snake_case(variant: &str) -> String {
    let mut out = String::new();
    for (at, letter) in variant.char_indices() {
        if at > 0 && letter.is_uppercase() {
            out.push('_');
        }
        out.push(letter.to_ascii_lowercase());
    }
    out
}

/// One of a few words: the words for the checks, and the type.
pub fn choice(name: &str, words: &[String]) -> String {
    let words: Vec<String> = words.iter().map(|word| format!("{word:?}")).collect();
    let line = format!("export const {name} = [{}] as const;", words.join(", "));
    let line = match line.len() <= 100 {
        true => line,
        false => format!(
            "export const {name} = [\n  {},\n] as const;",
            words.join(",\n  ")
        ),
    };
    format!("{line}\nexport type {name} = (typeof {name})[number];\n")
}

struct Renderer<'a> {
    known: BTreeSet<&'a str>,
    /// What the types so far lead to.
    leads_to: BTreeSet<String>,
}

impl Renderer<'_> {
    fn ty(&mut self, ty: &Type) -> String {
        let Type::Path(path) = ty else {
            panic!("the generator does not know this type");
        };
        let name = last(&path.path);
        let inner = match &path.path.segments.last().unwrap().arguments {
            PathArguments::AngleBracketed(list) => list.args.iter().find_map(|one| match one {
                GenericArgument::Type(inner) => Some(inner),
                _ => None,
            }),
            _ => None,
        };
        match (name.as_str(), inner) {
            ("String", None) => "string".into(),
            ("bool", None) => "boolean".into(),
            ("u8" | "u16" | "u32" | "u64" | "i32" | "i64", None) => "number".into(),
            ("Option", Some(inner)) => format!("{} | null", self.ty(inner)),
            ("Vec", Some(inner)) => {
                let inner = self.ty(inner);
                match inner.contains(' ') {
                    true => format!("({inner})[]"),
                    false => format!("{inner}[]"),
                }
            }
            (name, None) if self.known.contains(name) => {
                self.leads_to.insert(name.to_owned());
                name.to_owned()
            }
            _ => panic!("the generator does not know the type `{name}`"),
        }
    }

    /// `name: type`, or the type alone for one that is flattened.
    fn field(&mut self, field: &Field, written: Written, of: &str) -> Result<String, String> {
        let name = field.ident.as_ref().expect("a field with a name");
        let name = name.to_string().trim_start_matches("r#").to_owned();
        let mut attrs = Attributes::new(&field.attrs, &format!("{of}.{name}"));
        let is_flat = attrs.flag("flatten");
        let has_default = attrs.flag("default");
        let is_left_out = match attrs.value("skip_serializing_if").as_deref() {
            None => false,
            Some("Option::is_none" | "std::ops::Not::not") => true,
            Some(other) => panic!("{of}.{name}: when is `{other}`?"),
        };
        attrs.end();
        let ty = self.ty(&field.ty);
        if is_flat {
            return Err(ty);
        }
        let is_option = ty.ends_with(" | null");
        Ok(match written {
            Written::ByServer if is_left_out => {
                format!("{name}?: {}", ty.trim_end_matches(" | null"))
            }
            Written::ByWeb if is_option || has_default => format!("{name}?: {ty}"),
            _ => format!("{name}: {ty}"),
        })
    }

    fn fields(
        &mut self,
        fields: &Fields,
        written: Written,
        of: &str,
    ) -> (Vec<String>, Vec<String>) {
        let (mut own, mut flat) = (Vec::new(), Vec::new());
        for field in fields {
            match self.field(field, written, of) {
                Ok(field) => own.push(field),
                Err(ty) => flat.push(ty),
            }
        }
        (own, flat)
    }

    fn structure(&mut self, one: &ItemStruct, written: Written) -> String {
        let name = one.ident.to_string();
        let mut attrs = Attributes::new(&one.attrs, &name);
        attrs.flag("deny_unknown_fields");
        // Read through another type, which takes at least what the server writes.
        if attrs.flag("from") {
            assert!(
                written == Written::ByServer,
                "{name}: read through another type"
            );
        }
        attrs.end();
        assert!(
            matches!(one.fields, Fields::Named(_)),
            "{name}: fields without names"
        );
        let (own, flat) = self.fields(&one.fields, written, &name);
        let body = format!("{{\n  {};\n}}", own.join(";\n  "));
        match flat.is_empty() {
            true => format!("export interface {name} {body}\n"),
            false => format!("export type {name} = {} & {body};\n", flat.join(" & ")),
        }
    }

    fn enumeration(&mut self, one: &ItemEnum, written: Written) -> String {
        let name = one.ident.to_string();
        let mut attrs = Attributes::new(&one.attrs, &name);
        let case = attrs.value("rename_all");
        assert_eq!(case.as_deref(), Some("snake_case"), "{name}: rename_all");
        attrs.flag("deny_unknown_fields");
        let tag = attrs.value("tag");
        attrs.end();
        for variant in &one.variants {
            Attributes::new(&variant.attrs, &format!("{name}::{}", variant.ident)).end();
        }
        let Some(tag) = tag else {
            let is_plain = |variant: &syn::Variant| matches!(variant.fields, Fields::Unit);
            assert!(one.variants.iter().all(is_plain), "{name} has no tag");
            let words: Vec<String> = one
                .variants
                .iter()
                .map(|variant| snake_case(&variant.ident.to_string()))
                .collect();
            return choice(&name, &words);
        };
        let mut variants = String::new();
        for variant in &one.variants {
            let word = snake_case(&variant.ident.to_string());
            let of = format!("{name}::{}", variant.ident);
            assert!(
                !matches!(variant.fields, Fields::Unnamed(_)),
                "{of}: fields without names"
            );
            let (mut own, flat) = self.fields(&variant.fields, written, &of);
            assert!(flat.is_empty(), "{of}: flattened");
            own.insert(0, format!("{tag}: {word:?}"));
            let line = format!("\n  | {{ {} }}", own.join("; "));
            variants.push_str(&match line.len() <= 100 {
                true => line,
                false => format!("\n  | {{\n      {};\n    }}", own.join(";\n      ")),
            });
        }
        format!("export type {name} ={variants};\n")
    }
}

/// All types of the modules `whole` without those of `not`, the types `also`, and what they lead to.
/// `made_apart` are known and not made here.
pub fn render(
    modules: &[Module],
    whole: &[&str],
    also: &[&str],
    not: &[&str],
    made_apart: &[&str],
) -> String {
    let declared: Vec<(&str, Declared)> = modules
        .iter()
        .flat_map(|module| module.types().map(|one| (module.name.as_str(), one)))
        .collect();
    let mut known: BTreeSet<&str> = made_apart.iter().copied().collect();
    for name in also.iter().chain(not) {
        let is_there = declared.iter().any(|(_, one)| one.name == *name);
        assert!(is_there, "there is no `{name}`");
    }
    known.extend(declared.iter().map(|(_, one)| one.name.as_str()));

    let mut renderer = Renderer {
        known,
        leads_to: also.iter().map(|name| (*name).to_owned()).collect(),
    };
    let mut made: BTreeMap<usize, String> = BTreeMap::new();
    loop {
        let before = made.len();
        for (at, (module, one)) in declared.iter().enumerate() {
            let is_whole = whole.contains(module) && !not.contains(&one.name.as_str());
            if made.contains_key(&at) || !(is_whole || renderer.leads_to.contains(&one.name)) {
                continue;
            }
            let text = match one.shape {
                Shape::Struct(item) => renderer.structure(item, one.written),
                Shape::Enum(item) => renderer.enumeration(item, one.written),
            };
            made.insert(at, text);
        }
        if made.len() == before {
            break;
        }
    }

    let mut names = BTreeSet::new();
    let mut out = String::new();
    let mut module = "";
    for (at, text) in &made {
        let (of, one) = &declared[*at];
        assert!(names.insert(&one.name), "two types are called {}", one.name);
        if *of != module {
            out.push_str(&format!("// {of}.rs\n\n"));
            module = of;
        }
        out.push_str(text);
        out.push('\n');
    }
    format!("{}\n", out.trim_end())
}

#[cfg(test)]
mod tests {
    use super::{render, Module};

    fn made(source: &str) -> String {
        render(&[Module::read("a".into(), source)], &["a"], &[], &[], &[])
    }

    #[test]
    fn what_may_be_missing_depends_on_who_writes() {
        let fields = "{ a: Option<u64>, #[serde(default)] b: Vec<Option<String>>, \
             #[serde(default, skip_serializing_if = \"Option::is_none\")] c: Option<i64>, \
             #[serde(default, skip_serializing_if = \"std::ops::Not::not\")] d: bool }";
        let sent = made(&format!(
            "#[derive(Serialize, Deserialize)] struct A {fields}"
        ));
        let wanted = "export interface A {\n  a: number | null;\n  b: (string | null)[];\n  \
             c?: number;\n  d?: boolean;\n}\n";
        assert_eq!(sent, format!("// a.rs\n\n{wanted}"));
        for taken in [
            "#[derive(Deserialize)] struct A",
            "#[derive(Serialize, Deserialize)] struct ARequest",
        ] {
            let taken = made(&format!("{taken} {fields}"));
            assert!(taken.contains(
                " {\n  a?: number | null;\n  b?: (string | null)[];\n  c?: number | null;\n  \
                 d?: boolean;\n}"
            ));
        }
    }

    #[test]
    fn flattened_types_and_tags_become_part_of_the_object() {
        let types = made(
            "#[derive(Serialize)] struct A { b: u8, #[serde(flatten)] kind: B }\n\
             #[derive(Serialize)] #[serde(tag = \"type\", rename_all = \"snake_case\")]\n\
             enum B { S3 { key: String }, NotThere }\n\
             struct NotOnTheWire { x: std::time::Instant }",
        );
        assert_eq!(
            types,
            "// a.rs\n\nexport type A = B & {\n  b: number;\n};\n\nexport type B =\n  \
             | { type: \"s3\"; key: string }\n  | { type: \"not_there\" };\n"
        );
    }

    #[test]
    fn a_shape_it_does_not_know_is_no_guess() {
        for source in [
            "#[derive(Serialize)] struct A { #[serde(rename = \"b\")] a: u8 }",
            "#[derive(Serialize)] struct A { a: u8, b: SystemTime }",
            "#[derive(Serialize)] struct A(u8);",
            "#[derive(Serialize)] #[serde(rename_all = \"camelCase\")] struct A { a: u8 }",
            "#[derive(Serialize)] enum A { B }",
            "#[derive(Serialize)] #[serde(rename_all = \"snake_case\")] enum A { B { c: u8 } }",
            "#[derive(Serialize)] #[serde(into = \"u8\")] struct A { a: u8 }",
        ] {
            let source = source.to_owned();
            let ended = std::panic::catch_unwind(move || made(&source));
            assert!(ended.is_err());
        }
    }
}
