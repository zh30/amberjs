//! Argument normalization for `amber create`.

const KNOWN_TEMPLATES: &[&str] = &["js", "ts"];

/// Whether `s` is a supported project template (`js` or `ts`).
pub fn is_create_template(s: &str) -> bool {
    KNOWN_TEMPLATES.contains(&s)
}

/// Normalize `(name, template)` from the CLI into `(project_name, js|ts)`.
///
/// Supports `amber create ts my-app`, `amber create my-app ts`, and mistaken
/// `amber create react my-app` (framework name in the first slot).
pub fn normalize_create_args(name: String, template: String) -> (String, String) {
    if is_create_template(name.as_str()) && !is_create_template(template.as_str()) {
        return (template, name);
    }
    if is_create_template(template.as_str()) {
        return (name, template);
    }
    if !is_create_template(name.as_str()) {
        return (template, "js".to_string());
    }
    (name, template)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_before_name() {
        assert_eq!(
            normalize_create_args("ts".into(), "app1".into()),
            ("app1".into(), "ts".into())
        );
    }

    #[test]
    fn name_before_template() {
        assert_eq!(
            normalize_create_args("app1".into(), "js".into()),
            ("app1".into(), "js".into())
        );
    }

    #[test]
    fn mistaken_framework_template_uses_second_positional_as_name() {
        assert_eq!(
            normalize_create_args("react".into(), "app1".into()),
            ("app1".into(), "js".into())
        );
    }
}
