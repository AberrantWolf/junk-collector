use crate::*;

impl CollectionService {
    pub fn create_user(
        &self,
        authenticated: &AuthenticatedPrincipal,
        username: &str,
        password: &str,
        administrator: bool,
        multi_user: bool,
        context: &CommandContext,
    ) -> Result<UserId> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        let request = (username, Digest::sha256(password.as_bytes()), administrator);
        self.execute_command(actor, context, "account.create", &request, |effects| {
            if !multi_user {
                return Err(Error::Invalid(
                    "Account creation is disabled in single-user mode. Set multi_user = true in the server configuration and restart.".into(),
                ));
            }
            effects.create_user(username, password, administrator)
        })
    }
    pub fn accounts(
        &self,
        authenticated: &AuthenticatedPrincipal,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<AccountView>> {
        self.require_administrator(&authenticated.principal)?;
        if search.len() > 256
            || cursor.is_some_and(|value| value.len() > 256)
            || !(1..=100).contains(&limit)
        {
            return Err(Error::Invalid("invalid account search or page size".into()));
        }
        self.administration.accounts_page(search, cursor, limit)
    }
    pub fn update_account(
        &self,
        authenticated: &AuthenticatedPrincipal,
        request: AccountUpdate,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        self.require_administrator(&authenticated.principal)?;
        self.execute_command(
            &authenticated.principal,
            context,
            "account.update",
            &request,
            |effects| {
                effects.update_account(
                    request.user,
                    request.expected_revision,
                    &request.display_name,
                    request.enabled,
                    request.administrator,
                )
            },
        )
    }
    /// An administrator sets another account's password. The receipt holds
    /// a slow hash of the password, never the password itself.
    pub fn reset_account_password(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user: UserId,
        expected: Revision,
        password: &str,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        security::administrator_password_reset(actor.user_id, user, password)?;
        let binding = self
            .authentication
            .password_change_binding(user, context.key(), password)?;
        self.execute_command(
            actor,
            context,
            "account.password.reset",
            &(user, expected, binding),
            |effects| effects.reset_password(actor.user_id, user, expected, password),
        )
    }
    pub fn enabled_administrators(&self, actor: &Principal) -> Result<u64> {
        self.require_administrator(actor)?;
        self.administration.enabled_administrators()
    }
    pub fn update_profile(
        &self,
        authenticated: &AuthenticatedPrincipal,
        expected: Revision,
        display_name: &str,
        context: &CommandContext,
    ) -> Result<AccountView> {
        self.require_recent_authentication(authenticated)?;
        let current = self
            .administration
            .account(authenticated.principal.user_id)?;
        let request = (expected, display_name);
        self.execute_command(
            &authenticated.principal,
            context,
            "profile.update",
            &request,
            |effects| {
                effects.update_account(
                    current.id,
                    expected,
                    display_name,
                    current.enabled,
                    current.administrator,
                )
            },
        )
    }
    pub(crate) fn browser_security_session(
        &self,
        actor: &AuthenticatedPrincipal,
    ) -> Result<DeviceId> {
        if actor.credential_kind != CredentialKind::BrowserSession {
            return Err(Error::Forbidden);
        }
        self.require_recent_authentication(actor)?;
        actor.principal.device_id.ok_or(Error::Unauthenticated)
    }
    pub fn change_password(
        &self,
        actor: &AuthenticatedPrincipal,
        expected: Revision,
        password: &str,
        confirmation: &str,
        context: &CommandContext,
    ) -> Result<Revision> {
        let session = self.browser_security_session(actor)?;
        if password != confirmation || !(12..=1024).contains(&password.len()) {
            return Err(Error::Invalid(
                "Passwords must match and be 12–1024 bytes".into(),
            ));
        }
        let binding = self.authentication.password_change_binding(
            actor.principal.user_id,
            context.key(),
            password,
        )?;
        self.execute_command(
            &actor.principal,
            context,
            "security.password.change",
            &(expected, binding),
            |effects| effects.change_password(actor.principal.user_id, session, expected, password),
        )
    }
    pub fn revoke_other_access(
        &self,
        actor: &AuthenticatedPrincipal,
        context: &CommandContext,
    ) -> Result<()> {
        let session = self.browser_security_session(actor)?;
        self.execute_command(
            &actor.principal,
            context,
            "security.other_access.revoke",
            &session,
            |effects| effects.revoke_other_access(actor.principal.user_id, session),
        )
    }
    /// Single-user presentation intentionally exposes only the configured default login.
    pub fn default_login_username(&self) -> Result<String> {
        self.administration.default_username()
    }
    pub fn default_user_id(&self, actor: &Principal) -> Result<UserId> {
        self.require_administrator(actor)?;
        self.administration.default_user_id()
    }
    pub fn profile(&self, authenticated: &AuthenticatedPrincipal) -> Result<AccountView> {
        self.administration.account(authenticated.principal.user_id)
    }
    pub fn reassign_default(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user: UserId,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        self.require_administrator(&authenticated.principal)?;
        self.execute_command(
            &authenticated.principal,
            context,
            "account.default.reassign",
            &user,
            |effects| effects.reassign_default(user),
        )
    }
    pub fn reindex(
        &self,
        authenticated: &AuthenticatedPrincipal,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.require_administrator(actor)?;
        self.execute_command(actor, context, "projection.reindex", &(), |effects| {
            effects.reindex()
        })
    }
    pub fn login(
        &self,
        username: &str,
        password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication.login(username, password, label)
    }
    pub fn authenticate(&self, token: &str) -> Result<AuthenticatedPrincipal> {
        self.authentication.authenticate(token)
    }
    pub fn authenticate_native(&self, credential: &str) -> Result<AuthenticatedPrincipal> {
        self.authentication.authenticate_native(credential)
    }
    pub fn revoke_session(
        &self,
        authenticated: &AuthenticatedPrincipal,
        device: DeviceId,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(actor, context, "session.revoke", &device, |effects| {
            effects.revoke_session(actor.user_id, device)
        })
    }
    pub fn sessions(&self, authenticated: &AuthenticatedPrincipal) -> Result<Vec<SessionView>> {
        self.authentication.sessions(
            authenticated.principal.user_id,
            authenticated.principal.device_id,
        )
    }
    pub fn sessions_page(
        &self,
        authenticated: &AuthenticatedPrincipal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<SessionView>> {
        validate_security_page(cursor, limit)?;
        self.authentication.sessions_page(
            authenticated.principal.user_id,
            authenticated.principal.device_id,
            cursor,
            limit,
        )
    }
    pub fn replace_recovery_codes(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<Vec<String>> {
        self.require_recent_authentication(authenticated)?;
        self.authentication
            .replace_recovery_codes(authenticated.principal.user_id)
    }
    pub fn recovery_codes_status(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<RecoveryCodesStatus> {
        let record = self
            .authentication
            .recovery_codes_record(authenticated.principal.user_id)?;
        // Ask once: until the person has ever made codes or said not now.
        Ok(RecoveryCodesStatus {
            unused: record.unused,
            made_at: record.made_at,
            ever_made: record.ever_made,
            ask: !record.ever_made && !record.dismissed,
        })
    }
    pub fn dismiss_recovery_prompt(&self, authenticated: &AuthenticatedPrincipal) -> Result<()> {
        self.authentication
            .dismiss_recovery_prompt(authenticated.principal.user_id)
    }
    pub fn recover_account(
        &self,
        username: &str,
        code: &str,
        new_password: &str,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication
            .consume_recovery_code(username, code, new_password, label)
    }
    pub fn start_enrollment(&self, label: &str, verification_url: &str) -> Result<EnrollmentStart> {
        self.enrollments
            .start_enrollment(None, label, verification_url)
    }
    pub fn preview_enrollment(
        &self,
        actor: &AuthenticatedPrincipal,
        code: &str,
    ) -> Result<EnrollmentView> {
        self.enrollments
            .preview_enrollment(actor.principal.user_id, code)
    }
    pub fn enrollment_status(
        &self,
        id: EnrollmentId,
        secret: &str,
        cancel: bool,
    ) -> Result<EnrollmentView> {
        self.enrollments.enrollment_status(id, secret, cancel)
    }
    pub fn approve_enrollment(
        &self,
        authenticated: &AuthenticatedPrincipal,
        user_code: &str,
    ) -> Result<EnrollmentView> {
        self.require_recent_authentication(authenticated)?;
        self.enrollments
            .approve_enrollment(authenticated.principal.user_id, user_code)
    }
    pub fn cancel_enrollment(
        &self,
        authenticated: &AuthenticatedPrincipal,
        enrollment: EnrollmentId,
    ) -> Result<()> {
        self.enrollments
            .cancel_enrollment(authenticated.principal.user_id, enrollment)
    }
    pub fn complete_enrollment(
        &self,
        enrollment: EnrollmentId,
        completion_secret: &str,
    ) -> Result<NativeCredentialIssue> {
        self.enrollments
            .complete_enrollment(enrollment, completion_secret)
    }
    pub fn renew_native_credential(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<NativeCredentialIssue> {
        if authenticated.credential_kind != CredentialKind::NativeCredential {
            return Err(Error::Forbidden);
        }
        let credential = authenticated
            .principal
            .device_id
            .map(|id| NativeCredentialId(id.0))
            .ok_or(Error::CredentialRevoked)?;
        self.enrollments
            .renew_native_credential(authenticated.principal.user_id, credential)
    }
    pub fn native_devices(
        &self,
        authenticated: &AuthenticatedPrincipal,
    ) -> Result<Vec<NativeDeviceView>> {
        self.enrollments
            .native_devices(authenticated.principal.user_id)
    }
    pub fn native_devices_page(
        &self,
        authenticated: &AuthenticatedPrincipal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<NativeDeviceView>> {
        validate_security_page(cursor, limit)?;
        self.enrollments
            .native_devices_page(authenticated.principal.user_id, cursor, limit)
    }
    pub fn revoke_native_device(
        &self,
        authenticated: &AuthenticatedPrincipal,
        credential: NativeCredentialId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(
            actor,
            context,
            "native_credential.revoke",
            &(credential, expected),
            |effects| effects.revoke_native_device(actor.user_id, credential, expected),
        )
    }
    pub fn logout_session(&self, actor: &Principal, device: DeviceId) -> Result<()> {
        self.authentication.revoke_session(actor.user_id, device)
    }
    pub fn username(&self, actor: &Principal) -> Result<String> {
        self.authentication.username(actor.user_id)
    }
    pub fn user_by_name_for_authentication(&self, username: &str) -> Result<UserId> {
        self.authentication.user_by_name(username)
    }
    pub fn passkeys(&self, user: UserId) -> Result<Vec<StoredPasskey>> {
        self.authentication.passkeys(user)
    }
    pub fn passkeys_page(
        &self,
        actor: &Principal,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<PasskeyView>> {
        validate_security_page(cursor, limit)?;
        self.authentication
            .passkeys_page(actor.user_id, cursor, limit)
    }
    pub fn register_passkey(
        &self,
        authenticated: &AuthenticatedPrincipal,
        credential_id: &str,
        credential: serde_json::Value,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        self.authentication.insert_passkey(
            authenticated.principal.user_id,
            credential_id,
            credential,
        )
    }
    pub fn complete_verified_passkey_authentication(
        &self,
        user: UserId,
        passkey: PasskeyId,
        expected_revision: Revision,
        expected_record: serde_json::Value,
        credential: serde_json::Value,
        label: &str,
    ) -> Result<(String, AuthenticatedPrincipal)> {
        self.authentication.complete_passkey_authentication(
            user,
            passkey,
            expected_revision,
            expected_record,
            credential,
            label,
        )
    }
    pub fn revoke_passkey(
        &self,
        authenticated: &AuthenticatedPrincipal,
        passkey: PasskeyId,
        expected: Revision,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.execute_command(
            actor,
            context,
            "passkey.revoke",
            &(passkey, expected),
            |effects| effects.revoke_passkey(actor.user_id, passkey, expected),
        )
    }
    pub fn grant(
        &self,
        authenticated: &AuthenticatedPrincipal,
        collection: CollectionId,
        user: UserId,
        role: Role,
        context: &CommandContext,
    ) -> Result<()> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.authorize(actor, collection, Action::ManageAccess)?;
        let current = self.access.grant_for_user(collection, user)?;
        let expected = current.map_or(Revision(0), |grant| grant.revision);
        let request = (collection, user, role);
        self.execute_command(actor, context, "grant.set", &request, |effects| {
            effects.set_grant(actor.user_id, collection, user, expected, Some(role))
        })
        .map(|_| ())
    }
    pub fn grants(
        &self,
        actor: &Principal,
        collection: CollectionId,
        search: &str,
        cursor: Option<&str>,
        limit: u16,
    ) -> Result<Page<GrantView>> {
        self.authorize(actor, collection, Action::ManageAccess)?;
        if search.len() > 256
            || cursor.is_some_and(|value| value.len() > 256)
            || !(1..=100).contains(&limit)
        {
            return Err(Error::Invalid("invalid access search or page size".into()));
        }
        self.access.grants(collection, search, cursor, limit)
    }
    /// The enabled account a collection Owner named when giving access.
    /// The sign-in lookup answers `Unauthenticated` for an unknown name;
    /// here it is a plain "no such account". This tells an Owner no more
    /// than they could learn already: giving access by name works for any
    /// enabled account.
    pub(crate) fn account_named(&self, username: &str) -> Result<UserId> {
        self.authentication
            .user_by_name(username)
            .map_err(|error| match error {
                Error::Unauthenticated => Error::UnknownAccount,
                other => other,
            })
    }
    pub fn grant_for_username(
        &self,
        actor: &Principal,
        collection: CollectionId,
        username: &str,
    ) -> Result<Option<GrantView>> {
        self.authorize(actor, collection, Action::ManageAccess)?;
        let user = self.account_named(username)?;
        self.access.grant_for_user(collection, user)
    }
    pub fn set_grant(
        &self,
        authenticated: &AuthenticatedPrincipal,
        collection: CollectionId,
        username: &str,
        expected: Revision,
        role: Option<Role>,
        context: &CommandContext,
    ) -> Result<Option<GrantView>> {
        self.require_recent_authentication(authenticated)?;
        let actor = &authenticated.principal;
        self.authorize(actor, collection, Action::ManageAccess)?;
        let user = self.account_named(username)?;
        let request = (collection, user, expected, role);
        self.execute_command(actor, context, "grant.update", &request, |effects| {
            effects.set_grant(actor.user_id, collection, user, expected, role)
        })
    }
}

pub(crate) fn deterministic_collection_id(user: UserId, key: &str) -> CollectionId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] =
        Sha256::digest(format!("junk-collector:collection-create:{user}:{key}"))[..16]
            .try_into()
            .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    CollectionId(uuid::Uuid::from_bytes(bytes))
}

pub(crate) fn deterministic_inventory_uuid(
    owner: impl std::fmt::Display,
    kind: &str,
    key: &str,
) -> uuid::Uuid {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("junk-collector:{kind}:{owner}:{key}"))[..16]
        .try_into()
        .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

pub(crate) fn deterministic_specimen_id(user: UserId, key: &str) -> SpecimenId {
    SpecimenId(deterministic_inventory_uuid(user, "specimen-create", key))
}

pub(crate) fn deterministic_component_id(user: UserId, key: &str) -> ComponentId {
    ComponentId(deterministic_inventory_uuid(user, "component-create", key))
}

pub(crate) fn deterministic_carrier_id(user: UserId, key: &str) -> CarrierId {
    CarrierId(deterministic_inventory_uuid(user, "carrier-create", key))
}

pub(crate) fn deterministic_loan_id(user: UserId, key: &str) -> LoanId {
    LoanId(deterministic_inventory_uuid(user, "loan-start", key))
}

pub(crate) fn validate_bounded_text(value: &str, label: &str, required: bool) -> Result<()> {
    if (required && value.trim().is_empty()) || value.len() > 4096 {
        return Err(Error::Invalid(format!(
            "{label} {} and must be at most 4096 bytes",
            if required {
                "is required"
            } else {
                "is optional"
            }
        )));
    }
    Ok(())
}

pub(crate) fn validate_specimen_details(details: &SpecimenDetails) -> Result<()> {
    validate_bounded_text(&details.label, "specimen label", true)?;
    if let Some(notes) = &details.private_notes {
        validate_bounded_text(notes, "private notes", false)?;
    }
    if let Some(acquisition) = &details.acquisition {
        if let Some(source) = &acquisition.source {
            validate_bounded_text(source, "acquisition source", false)?;
        }
        if let Some(cost) = &acquisition.cost {
            cost.validate()?;
        }
    }
    Ok(())
}

pub(crate) fn validate_component_details(details: &ComponentDetails) -> Result<()> {
    validate_bounded_text(&details.label, "component label", true)?;
    if let Some(carrier) = &details.carrier {
        validate_bounded_text(&carrier.label, "carrier label", true)?;
        if !details.kind.data_bearing() {
            return Err(Error::Invalid(
                "a non-data-bearing component cannot have a carrier".into(),
            ));
        }
        if matches!(carrier.kind, CarrierKind::Case | CarrierKind::Booklet) {
            return Err(Error::Invalid(
                "cases and booklets cannot have carrier identity".into(),
            ));
        }
    }
    Ok(())
}

pub(crate) fn specimen_mut(item: &mut Item, specimen_id: SpecimenId) -> Result<&mut Specimen> {
    item.specimens
        .iter_mut()
        .find(|specimen| specimen.id == specimen_id)
        .ok_or(Error::NotFound)
}

pub(crate) fn deterministic_asset_id(user: UserId, key: &str) -> AssetId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("junk-collector:cover-publish:{user}:{key}"))
        [..16]
        .try_into()
        .expect("SHA-256 prefix has fixed length");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    AssetId(uuid::Uuid::from_bytes(bytes))
}

pub(crate) fn deterministic_new_asset_id(user: UserId, key: &str) -> AssetId {
    AssetId(deterministic_inventory_uuid(user, "asset-create", key))
}

pub(crate) fn validate_asset_upload(kind: &AssetKind, alt_text: &str, bytes: &[u8]) -> Result<()> {
    if !matches!(
        kind,
        AssetKind::Cover | AssetKind::Photo | AssetKind::Scan | AssetKind::Document
    ) {
        return Err(Error::Invalid(
            "asset kind must be cover, photo, scan, or document".into(),
        ));
    }
    if bytes.len() > MAX_ASSET_BYTES || alt_text.len() > 4096 {
        return Err(Error::Invalid("asset exceeds upload limit".into()));
    }
    Ok(())
}

pub(crate) fn deterministic_job_id(user: UserId, operation: &str, key: &str) -> JobId {
    use sha2::{Digest as _, Sha256};
    let mut bytes: [u8; 16] = Sha256::digest(format!("{user}:{operation}:{key}").as_bytes())[..16]
        .try_into()
        .expect("SHA-256 prefix");
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    JobId(uuid::Uuid::from_bytes(bytes))
}

pub(crate) fn validate_security_page(cursor: Option<&str>, limit: u16) -> Result<()> {
    if cursor.is_some_and(|value| value.len() > 128) || !(1..=100).contains(&limit) {
        return Err(Error::Invalid("invalid security page".into()));
    }
    Ok(())
}

/// New digital packages share playable files and covers; companions need review.
pub(crate) fn default_import_visibility(file_audio: bool, name: &str) -> Visibility {
    let basename = name.rsplit('/').next().unwrap_or(name).to_ascii_lowercase();
    let ordinary_cover = basename.rsplit_once('.').is_some_and(|(stem, ext)| {
        ["cover", "folder", "front"].contains(&stem)
            && ["jpg", "jpeg", "png", "webp"].contains(&ext)
    });
    if file_audio && !collector_modules::music::files::is_audio_name(name) && !ordinary_cover {
        Visibility::Curators
    } else {
        Visibility::Shared
    }
}
