#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct FunctionDeclarationId(pub usize);

#[derive(Clone)]
pub struct FunctionDeclaration {
    pub name: String,
    pub inputs: Vec<FunctionParameterDeclaration>,
    pub output_type: crate::infer::EType,
}

#[derive(Clone)]
pub struct FunctionParameterDeclaration {
    pub name: String,
    /// `None` means unconstrained (any value), not the `None` type.
    pub r#type: Option<crate::infer::EType>,
}

/// Name, parameters (name and constraint), result type.
type CatalogueRow = (
    &'static str,
    Vec<(&'static str, Option<crate::infer::EType>)>,
    crate::infer::EType,
);

/// The defined function set; a declaration's id is its row index, so only append rows.
pub fn catalogue() -> std::collections::HashMap<FunctionDeclarationId, FunctionDeclaration> {
    let integer = || crate::infer::EType::Int(None);
    let boolean = || crate::infer::EType::Bool(None);
    let string = || crate::infer::EType::String(None);
    let character = || crate::infer::EType::Char(None);
    let text = || crate::infer::EType::SumType(vec![character(), string()]);
    let or_none =
        |t: crate::infer::EType| crate::infer::EType::SumType(vec![t, crate::infer::EType::None]);
    let any = || None;
    let int2 = |a: &'static str, b: &'static str| vec![(a, Some(integer())), (b, Some(integer()))];

    let table: Vec<CatalogueRow> = vec![
        // Arithmetic
        ("+", int2("summand1", "summand2"), integer()),
        ("-", int2("minuend", "subtrahend"), integer()),
        ("*", int2("factor1", "factor2"), integer()),
        ("/", int2("dividend", "divisor"), or_none(integer())),
        ("mod", int2("dividend", "divisor"), or_none(integer())),
        ("neg", vec![("number", Some(integer()))], integer()),
        // Comparison; `=` and `!=` accept any values.
        ("=", vec![("left", any()), ("right", any())], boolean()),
        ("!=", vec![("left", any()), ("right", any())], boolean()),
        ("<", int2("left", "right"), boolean()),
        (">", int2("left", "right"), boolean()),
        ("<=", int2("left", "right"), boolean()),
        (">=", int2("left", "right"), boolean()),
        // Logic; no short-circuit, every argument is evaluated.
        (
            "&&",
            vec![("left", Some(boolean())), ("right", Some(boolean()))],
            boolean(),
        ),
        (
            "||",
            vec![("left", Some(boolean())), ("right", Some(boolean()))],
            boolean(),
        ),
        ("!", vec![("operand", Some(boolean()))], boolean()),
        // String
        ("len", vec![("str", Some(string()))], integer()),
        (
            "charAt",
            vec![("str", Some(string())), ("i", Some(integer()))],
            or_none(character()),
        ),
        (
            "concat",
            vec![("left", Some(text())), ("right", Some(text()))],
            string(),
        ),
        (
            "substr",
            vec![
                ("str", Some(string())),
                ("begin", Some(integer())),
                ("length", Some(integer())),
            ],
            or_none(string()),
        ),
        // Math
        ("min", int2("left", "right"), integer()),
        ("max", int2("left", "right"), integer()),
        ("abs", vec![("number", Some(integer()))], integer()),
    ];

    table
        .into_iter()
        .enumerate()
        .map(|(index, (name, inputs, output_type))| {
            (
                FunctionDeclarationId(index),
                FunctionDeclaration {
                    name: name.to_string(),
                    inputs: inputs
                        .into_iter()
                        .map(|(name, r#type)| FunctionParameterDeclaration {
                            name: name.to_string(),
                            r#type,
                        })
                        .collect(),
                    output_type,
                },
            )
        })
        .collect()
}
