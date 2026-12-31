use super::{Identity, IdentityError, Principal, session::lock_current_session, valid_username};

pub struct PrivateProfile {
    pub username: String,
    pub email: String,
    pub display_name: String,
    pub bio: String,
    pub show_bio: bool,
    pub version: i64,
}

pub struct PublicProfile {
    pub username: String,
    pub display_name: String,
    pub bio: Option<String>,
}

impl Identity {
    pub async fn private_profile(
        &self,
        principal: &Principal,
    ) -> Result<PrivateProfile, IdentityError> {
        let (username, email, display_name, bio, show_bio, version) = sqlx::query_as(
            "SELECT u.key, a.email_delivery, p.display_name, p.bio_document #>> '{}', p.show_bio, p.version
             FROM people.profiles p JOIN people.accounts a ON a.id = p.account_id
             JOIN people.usernames u ON u.account_id = a.id
             WHERE p.account_id = $1 AND u.kind = 'current'",
        )
        .bind(principal.account_id)
        .fetch_one(&self.pool)
        .await?;
        Ok(PrivateProfile {
            username,
            email,
            display_name,
            bio,
            show_bio,
            version,
        })
    }

    pub async fn public_profile(
        &self,
        username: &str,
    ) -> Result<Option<PublicProfile>, IdentityError> {
        let username = username.to_ascii_lowercase();
        if !valid_username(&username) {
            return Ok(None);
        }
        let profile: Option<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT u.key, p.display_name, CASE WHEN p.show_bio THEN p.bio_document #>> '{}' END
             FROM people.profiles p JOIN people.accounts a ON a.id = p.account_id
             JOIN people.usernames u ON u.account_id = a.id
             WHERE u.key = $1 AND u.kind = 'current' AND a.status = 'active'",
        )
        .bind(username)
        .fetch_optional(&self.pool)
        .await?;
        Ok(profile.map(|(username, display_name, bio)| PublicProfile {
            username,
            display_name,
            bio,
        }))
    }

    pub async fn update_profile(
        &self,
        principal: &Principal,
        display_name: &str,
        bio: &str,
        show_bio: bool,
        version: i64,
    ) -> Result<bool, IdentityError> {
        let display_name = display_name.trim();
        if !(1..=60).contains(&display_name.chars().count())
            || display_name.chars().any(char::is_control)
        {
            return Err(IdentityError::Invalid(
                "Имя должно содержать 1–60 видимых символов.",
            ));
        }
        if bio.chars().count() > 1000 || bio.contains('\0') {
            return Err(IdentityError::Invalid(
                "Описание должно содержать до 1000 символов.",
            ));
        }
        let mut transaction = self.pool.begin().await?;
        lock_current_session(&mut transaction, principal).await?;
        let result = sqlx::query(
            "UPDATE people.profiles SET display_name = $2, bio_document = to_jsonb($3::text),
             show_bio = $4, version = version + 1, updated_at = now() WHERE account_id = $1 AND version = $5",
        )
        .bind(principal.account_id)
        .bind(display_name)
        .bind(bio)
        .bind(show_bio)
        .bind(version)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(result.rows_affected() == 1)
    }
}
