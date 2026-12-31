#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderIdentityRef<'a> {
    provider_id: &'a str,
    auth_alias: Option<&'a str>,
    model_id: Option<&'a str>,
}

impl<'a> V3ProviderIdentityRef<'a> {
    pub fn new(
        provider_id: &'a str,
        auth_alias: Option<&'a str>,
        model_id: Option<&'a str>,
    ) -> Self {
        Self::try_new(provider_id, auth_alias, model_id)
            .expect("provider identity provider_id must not be empty")
    }

    pub fn try_new(
        provider_id: &'a str,
        auth_alias: Option<&'a str>,
        model_id: Option<&'a str>,
    ) -> Result<Self, &'static str> {
        if provider_id.trim().is_empty() {
            return Err("provider identity provider_id must not be empty");
        }
        if auth_alias.is_some_and(|value| value.trim().is_empty()) {
            return Err("provider identity auth_alias must not be empty when present");
        }
        if model_id.is_some_and(|value| value.trim().is_empty()) {
            return Err("provider identity model_id must not be empty when present");
        }
        Ok(Self {
            provider_id,
            auth_alias,
            model_id,
        })
    }

    pub const fn provider_id(self) -> &'a str {
        self.provider_id
    }

    pub const fn auth_alias(self) -> Option<&'a str> {
        self.auth_alias
    }

    pub const fn model_id(self) -> Option<&'a str> {
        self.model_id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct V3ProviderKeyRef<'a> {
    provider_id: &'a str,
    auth_alias: &'a str,
    model_id: &'a str,
}

impl<'a> V3ProviderKeyRef<'a> {
    pub fn new(provider_id: &'a str, auth_alias: &'a str, model_id: &'a str) -> Self {
        Self::try_new(provider_id, auth_alias, model_id)
            .expect("provider key ref fields must not be empty")
    }

    pub fn try_new(
        provider_id: &'a str,
        auth_alias: &'a str,
        model_id: &'a str,
    ) -> Result<Self, &'static str> {
        if provider_id.trim().is_empty()
            || auth_alias.trim().is_empty()
            || model_id.trim().is_empty()
        {
            return Err("provider key ref fields must not be empty");
        }
        Ok(Self {
            provider_id,
            auth_alias,
            model_id,
        })
    }

    pub const fn provider_id(self) -> &'a str {
        self.provider_id
    }

    pub const fn auth_alias(self) -> &'a str {
        self.auth_alias
    }

    pub const fn model_id(self) -> &'a str {
        self.model_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_key_ref_requires_non_empty_fields() {
        assert!(V3ProviderKeyRef::try_new("p", "key", "m").is_ok());
        assert!(V3ProviderKeyRef::try_new("", "key", "m").is_err());
        assert!(V3ProviderKeyRef::try_new("p", " ", "m").is_err());
        assert!(V3ProviderKeyRef::try_new("p", "key", "\t").is_err());
        let key_ref = V3ProviderKeyRef::new("p", "key", "m");
        assert_eq!(key_ref.provider_id(), "p");
        assert_eq!(key_ref.auth_alias(), "key");
        assert_eq!(key_ref.model_id(), "m");
    }

    #[test]
    fn provider_identity_ref_requires_provider_id() {
        assert!(V3ProviderIdentityRef::try_new(" ", None, None).is_err());
        assert!(V3ProviderIdentityRef::try_new("p", Some(" "), None).is_err());
        assert!(V3ProviderIdentityRef::try_new("p", None, Some("\t")).is_err());
        let identity = V3ProviderIdentityRef::try_new("p", Some("key"), Some("m")).unwrap();
        assert_eq!(identity.provider_id(), "p");
        assert_eq!(identity.auth_alias(), Some("key"));
        assert_eq!(identity.model_id(), Some("m"));
    }
}
