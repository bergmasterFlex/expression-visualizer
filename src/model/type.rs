/// How `none` is written wherever it is shown or typed.
pub const NONE_LITERAL: &str = "none";

#[derive(Debug, Clone)]
pub enum EType {
    Bool {
        value: Option<String>,
    },
    Int {
        value: Option<String>,
    },
    String {
        value: Option<String>,
    },
    Char {
        value: Option<String>,
    },
    /// Carries no payload, so every `none` equals every other.
    None {},
}

impl std::fmt::Display for EType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self.clone() {
            EType::Bool { value } => value.unwrap_or("Bool".to_string()),
            EType::Int { value } => value.unwrap_or("Integer".to_string()),
            EType::String { value } => {
                if let Some(value) = value {
                    format!("\"{}\"", value)
                } else {
                    "String".to_string()
                }
            }
            EType::Char { value } => {
                if let Some(value) = value {
                    format!("'{}'", value)
                } else {
                    "Char".to_string()
                }
            }
            EType::None {} => "None".to_string(),
        };
        write!(f, "{}", text)
    }
}
