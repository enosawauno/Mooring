//! 扫描密码解析的四条边界：谁优先、空串算什么、没有条目怎么办。

use super::password;

#[test]
fn what_the_user_typed_wins() {
    assert_eq!(
        password("typed", Some("stored".to_string())),
        Ok("typed".to_string())
    );
}

#[test]
fn an_empty_field_falls_back_to_the_vault() {
    assert_eq!(password("", Some("stored".to_string())), Ok("stored".to_string()));
}

#[test]
fn no_vault_entry_and_nothing_typed_is_an_error() {
    assert!(password("", None).is_err(), "空凭据不能交给系统去猜身份");
}

#[test]
fn an_empty_stored_password_is_not_a_password() {
    assert!(
        password("", Some(String::new())).is_err(),
        "空密码等于让系统拿当前身份去连，宁可要求重输"
    );
}
