//! A native selection carries its original arguments through the core queue.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;

#[derive(Clone, PartialEq, Deserialize, Serialize)]
pub(crate) struct Action {
    pub name: String,
    pub args: Vec<Value>,
}

impl Action {
    pub(crate) fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), args: vec![] }
    }

    pub(crate) fn one(name: impl Into<String>, arg: impl Into<Value>) -> Self {
        Self { name: name.into(), args: vec![arg.into()] }
    }

    pub(crate) fn two(name: impl Into<String>, first: impl Into<Value>, second: impl Into<Value>) -> Self {
        Self { name: name.into(), args: vec![first.into(), second.into()] }
    }
}

// Arguments can include search text and private library identifiers.
impl fmt::Debug for Action {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("Action").field("name", &self.name).field("arity", &self.args.len()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_are_values_and_debug_omits_their_contents() {
        let id = "x, \"private\" \\ \n 雪";
        let action = Action::two("play", id, false);
        assert_eq!(json!(action), json!({"name":"play","args":[id,false]}));
        assert!(!format!("{action:?}").contains("private"));
        assert!(Action::new("pickBack").args.is_empty());
        assert_eq!(Action::one("seriesOn", "").args, vec![json!("")]);
        assert_eq!(Action::two("arrangeMove", id, -1).args, vec![json!(id), json!(-1)]);
    }
}
