#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Str {
    Static(&'static str),
    Dynamic(Box<str>),
}
