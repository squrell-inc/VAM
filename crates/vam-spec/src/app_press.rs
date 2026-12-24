#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PressedBy {
    Person { name: String },
    Agent { name: String },
}
