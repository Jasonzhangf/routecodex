// @chip:circuit-pure
use super::*;

#[test]
fn sanitize_error_hint_extracts_json_fields_and_redacts_secrets() {
    let json_err = r#"{"error":{"message":"Model \"gpt-6.3-astra\" is not supported by any configured account in this group","type":"model_not_found"}}"#;
    assert_eq!(
        sanitize_error_hint(json_err),
        r#"type=model_not_found message=Model "gpt-6.3-astra" is not supported by any configured account in this group"#
    );

    let top_code = r#"{"code":"USER_INACTIVE","message":"User account is not active"}"#;
    assert_eq!(
        sanitize_error_hint(top_code),
        "code=USER_INACTIVE message=User account is not active"
    );

    let leaked = r#"{"error":{"type":"auth_error","message":"bad key sk-secret-123456"}}"#;
    assert_eq!(sanitize_error_hint(leaked), "[redacted]");
    assert_eq!(sanitize_error_hint("Authorization: Bearer abc"), "[redacted]");
}
