//! Double braces mark optional fill-in fields. Do not interpret paths, shell
//! variables or markup. Substituted text is never parsed a second time.
use super::store::MAX;

fn fields(raw: &str) -> impl Iterator<Item = (usize, usize, &str)> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        loop {
            let begin = pos + raw.get(pos..)?.find("{{")?;
            pos = begin + 2;
            let name = &raw[pos..];
            let end = name.find(['{', '}', '\n']).map(|i| pos + i)?;
            if raw[end..].starts_with("}}") {
                pos = end + 2;
                let key = raw[begin + 2..end].trim();
                if (1..=48).contains(&key.chars().count())
                    && key
                        .chars()
                        .all(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-'))
                {
                    return Some((begin, pos, key));
                }
            }
        }
    })
}

pub(super) fn names(raw: &str) -> Vec<&str> {
    let mut found = vec![];
    for (_, _, key) in fields(raw) {
        if !found.contains(&key) {
            if found.len() == 12 {
                return vec![];
            }
            found.push(key);
        }
    }
    found
}

pub(super) fn fill(raw: &str, values: &[(String, String)]) -> Result<String, &'static str> {
    if raw.len() > MAX {
        return Err("Use a shorter prompt.");
    }
    let mut s = String::new();
    let mut pos = 0;
    for (a, b, key) in fields(raw) {
        let Some((_, value)) = values
            .iter()
            .find(|(k, v)| k == key && !v.trim().is_empty())
        else {
            return Err("Fill in each field or insert the original text.");
        };
        s.push_str(&raw[pos..a]);
        if s.len() + value.len() > MAX {
            return Err("Filled prompt exceeds 64 KiB. Shorten a field.");
        }
        s.push_str(value);
        pos = b;
    }
    s.push_str(&raw[pos..]);
    if s.len() > MAX {
        return Err("Filled prompt exceeds 64 KiB. Shorten a field.");
    }
    Ok(s)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_recursion_or_environment_expansion() {
        let text = "Explain {{ topic }} to {{who}}. Include {{topic}}. $HOME";
        assert_eq!(names(text), ["topic", "who"]);
        assert!(fill(text, &[]).is_err());
        assert_eq!(
            fill(
                text,
                &[
                    ("topic".into(), "{{who}}".into()),
                    ("who".into(), "Ada".into())
                ]
            )
            .unwrap(),
            "Explain {{who}} to Ada. Include {{who}}. $HOME"
        );
        assert_eq!(names("{{  }} {{a.b}} {{未完成 {{行}} {{broken"), ["行"]);
        assert!(names(&(0..13).map(|i| format!("{{{{{i}}}}}")).collect::<String>()).is_empty());
    }
    #[test]
    fn expansion_is_bounded() {
        assert!(fill("{{x}}{{x}}", &[("x".into(), "a".repeat(MAX / 2 + 1))]).is_err());
        assert!(fill("{{x}}.", &[("x".into(), "a".repeat(MAX))]).is_err());
    }
}
