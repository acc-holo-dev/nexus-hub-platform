use askama::Template;

use crate::accounts::Viewer;

pub struct Chrome {
    pub title: String,
    pub links: Vec<NavItem>,
    pub signed_in: bool,
    pub display_name: String,
    pub profile_url: String,
    pub csrf: String,
}

pub struct NavItem {
    pub href: String,
    pub label: &'static str,
    pub active: bool,
    pub icon: &'static str,
}

fn link(href: &str, label: &'static str, key: &'static str, active: &str) -> NavItem {
    NavItem {
        href: href.into(),
        label,
        active: key == active,
        icon: key,
    }
}

impl Chrome {
    pub fn new(title: &str, active: &'static str, viewer: &Viewer) -> Self {
        let (display_name, profile_url, csrf) = viewer
            .as_ref()
            .map(|actor| {
                (
                    actor.display_name.clone(),
                    format!("/users/{}", actor.id),
                    actor.csrf.clone(),
                )
            })
            .unwrap_or_default();
        let mut links = vec![link("/", "Главная", "home", active)];
        if viewer.is_some() {
            links.push(link("/workspace", "Кабинет", "workspace", active));
            links.push(link(&profile_url, "Профиль", "profile", active));
        }
        Self {
            title: title.into(),
            links,
            signed_in: viewer.is_some(),
            display_name,
            profile_url,
            csrf,
        }
    }
}

#[derive(Template)]
#[template(path = "home.html")]
pub struct Home {
    pub chrome: Chrome,
}

#[derive(Template)]
#[template(path = "auth.html")]
pub struct Auth {
    pub chrome: Chrome,
    pub register: bool,
    pub message: String,
    pub next: String,
    pub username: String,
    pub email: String,
}

#[derive(Template)]
#[template(path = "workspace.html")]
pub struct Workspace {
    pub chrome: Chrome,
}

#[derive(Template)]
#[template(path = "profile.html")]
pub struct Profile {
    pub chrome: Chrome,
    pub display_name: String,
    pub username: String,
    pub bio: String,
    pub own: bool,
}

#[derive(Template)]
#[template(path = "edit_profile.html")]
pub struct EditProfile {
    pub chrome: Chrome,
    pub display_name: String,
    pub bio: String,
    pub message: String,
}

#[derive(Template)]
#[template(path = "error.html")]
pub struct ErrorPage {
    pub chrome: Chrome,
    pub message: String,
}
