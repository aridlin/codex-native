//! Explicit request settings for direct inference. Saved facts are user context,
//! never app instructions. They stay out of the local turn history.
use super::{Error, Value, json};

pub const MAX_NOTE_BYTES: usize = 32 * 1024;
#[derive(Default)]
pub struct Options<'a> {
    pub effort: Option<&'a str>,
    pub instructions: &'a str,
    pub memory: &'a str,
}
impl Options<'_> {
    pub(super) fn configure(
        &self,
        request: &mut Value,
        input: &mut Vec<Value>,
    ) -> Result<(), Error> {
        for text in [self.instructions, self.memory] {
            if text.len() > MAX_NOTE_BYTES || text.contains('\0') {
                return Err(Error::InvalidInput);
            }
        }
        if !self.instructions.trim().is_empty() {
            request["instructions"] = json!(self.instructions);
        }
        if !self.memory.trim().is_empty() {
            input.push(json!({"role":"user","content":format!("My saved personal context for this conversation. Use only what is relevant and defer to my current message if it differs.\n\n{}",self.memory)}));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn memory_is_separate_from_instructions_and_omitted_when_empty() {
        let mut req = json!({});
        let mut input = Vec::new();
        Options::default().configure(&mut req, &mut input).unwrap();
        assert_eq!(req, json!({}));
        assert!(input.is_empty());
        let example = Options {
            instructions: "Use metric.",
            memory: "My garden is in Łódź.",
            ..Default::default()
        };
        example.configure(&mut req, &mut input).unwrap();
        assert_eq!(req, json!({"instructions":"Use metric."}));
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["role"], "user");
        assert!(
            input[0]["content"]
                .as_str()
                .unwrap()
                .ends_with(example.memory)
        );
    }
    #[test]
    fn invalid_context_is_refused_before_any_mutation() {
        let mut req = json!({});
        let mut input = Vec::new();
        for bad in ["hidden\0value", &"x".repeat(MAX_NOTE_BYTES + 1)] {
            let example = Options {
                instructions: "Hello",
                memory: bad,
                ..Default::default()
            };
            assert!(example.configure(&mut req, &mut input).is_err());
            assert!(input.is_empty());
            assert_eq!(req, json!({}));
        }
    }
}
