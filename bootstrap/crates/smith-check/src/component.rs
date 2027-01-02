//! Target-independent WebAssembly Component Model WIT boundary specification
//! produced during component lowering and consumed by the component backend.

/// A WIT / Canonical ABI type corresponding to a Smith type at a component boundary.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum WitType {
    Bool,
    U8,
    S8,
    U16,
    S16,
    U32,
    S32,
    U64,
    S64,
    F32,
    F64,
    Char,
    String,
    List(Box<WitType>),
    Record {
        name: String,
        fields: Vec<(String, WitType)>,
    },
    Variant {
        name: String,
        cases: Vec<(String, Option<WitType>)>,
    },
    Option(Box<WitType>),
    Result {
        ok: Option<Box<WitType>>,
        err: Option<Box<WitType>>,
    },
    /// A Smith bounded integer range (e.g. `0..24` -> `min: 0, max: 23`, widened
    /// to `base` such as `WitType::U8` on export and range-validated on import).
    Range {
        base: Box<WitType>,
        min: i128,
        max: i128,
    },
}

/// A single function on a WIT interface or world export.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WitFunc {
    /// Original Smith function name.
    pub smith_name: String,
    /// WIT kebab-case function name.
    pub wit_name: String,
    /// `(wit_kebab_name, WitType)` parameters in order.
    pub params: Vec<(String, WitType)>,
    /// Optional return type (`None` for unit / void).
    pub result: Option<WitType>,
    /// For exported functions: index in `scalar::Program::functions`.
    /// For imported functions: `System::ComponentImport(idx)` index.
    pub index: usize,
}

/// A WIT `interface` representing one unhandled Smith algebraic effect.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WitInterface {
    /// Original Smith effect name.
    pub smith_name: String,
    /// WIT kebab-case interface name (e.g. `"ui"`).
    pub wit_name: String,
    /// Operations of the effect in declaration/use order.
    pub funcs: Vec<WitFunc>,
}

/// The complete WIT world & component boundary specification for a Smith program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentSpec {
    /// WIT package name (e.g. `"smith:app"`).
    pub package: String,
    /// WIT world name (e.g. `"app"`).
    pub world: String,
    /// Unhandled user-defined effects mapped 1:1 to WIT `import` interfaces.
    pub imports: Vec<WitInterface>,
    /// Built-in core effects (`console`, `entropy`, `fetch`, `sql`) present in the program.
    pub builtin_imports: Vec<(&'static str, &'static str)>,
    /// Exported entrypoints (`pub fn` and/or `main`).
    pub exports: Vec<WitFunc>,
    /// Whether `main` is exported via the `<start>` wrapper.
    pub export_start_as_main: bool,
}

/// Converts a Smith identifier (`snake_case` or `PascalCase`) into a valid WIT
/// `kebab-case` identifier.
pub fn to_kebab_case(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_lower_or_digit = false;
    for ch in name.chars() {
        if ch == '_' || ch == '-' || ch == '.' || ch == ' ' {
            if !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            prev_lower_or_digit = false;
        } else if ch.is_ascii_uppercase() {
            if prev_lower_or_digit && !out.ends_with('-') {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = false;
        } else {
            out.push(ch.to_ascii_lowercase());
            prev_lower_or_digit = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "item".to_string()
    } else {
        trimmed.to_string()
    }
}
