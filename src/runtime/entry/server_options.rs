use super::*;
use crate::localize::{self, Key};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Protocol { Auto, Https, Http }

impl Protocol {
    const CHOICES: [Self; 3] = [Self::Auto, Self::Https, Self::Http];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => localize::device().word(Key::LugeSetupAutoScheme),
            Self::Https => "HTTPS",
            Self::Http => "HTTP",
        }
    }
}

#[derive(Clone)]
struct Address {
    protocol: Protocol,
    host: String,
    port: Option<u16>,
    mount: String,
}

impl Address {
    fn parse(typed: &str) -> Option<Self> {
        let root = client::root(&signin::address(typed)).ok()?;
        let (scheme, tail) = root.split_once("://")?;
        let protocol = if !typed.contains("://") { Protocol::Auto }
            else if scheme == "http" { Protocol::Http } else { Protocol::Https };
        let (authority, mount) = tail.split_once('/').unwrap_or((tail,""));
        let end = if authority.starts_with('[') { authority.find(']')? + 1 }
            else { authority.find(':').unwrap_or(authority.len()) };
        let (host, suffix) = authority.split_at(end);
        let port = suffix.strip_prefix(':').and_then(|value| value.parse::<u16>().ok());
        if port == Some(0) { return None }
        Some(Self { protocol, host:host.into(), port, mount:mount.into() })
    }

    fn typed(&self) -> String {
        let scheme = match self.protocol { Protocol::Auto => "", Protocol::Http => "http://", Protocol::Https => "https://" };
        let mut typed = format!("{scheme}{}",self.host);
        if let Some(port) = self.port { typed.push_str(&format!(":{port}")); }
        if !self.mount.is_empty() {
            typed.push('/');
            typed.push_str(&self.mount);
        }
        typed
    }
}

impl Entry {
    fn restore_server_text(&self, typed: &str, error: &str) {
        let mut page = self.state.borrow().front.clone();
        if page["kind"] != "server" { return }
        page["value"] = typed.into();
        page["error"] = error.into();
        page["address_options_focus"] = true.into();
        self.draw(page);
    }

    pub(super) fn server_options(&self, typed: &str) {
        // Moving a household's server is the one address edit a limited viewer makes.
        if self.family_limited() && !self.move_current() { return }
        let lang = localize::device();
        let Some(address) = Address::parse(typed) else {
            return self.restore_server_text(typed,lang.word(Key::LugeSetupInvalidAddress));
        };
        self.draw_address_options(address,0);
    }

    fn draw_address_options(&self, address: Address, at: usize) {
        let lang = localize::device();
        let port = address.port.map_or_else(|| lang.word(Key::LugeSetupPortAuto).into(), |n| n.to_string());
        let again = address.clone();
        self.panel(json!({"title":lang.word(Key::LugeSetupAdvanced),"at":at,"resetFocus":true,"text":address.typed(),
            "lines":[{"label":lang.word(Key::LugeSetupProtocol),"value":address.protocol.label(),"more":true},
                {"label":lang.word(Key::LugeSetupPort),"value":port,"more":true},
                {"label":lang.word(Key::LugeSetupHideAdvanced)}]}),move |app,n| {
            match n {
                0 => app.choose_protocol(address.clone()),
                1 => app.choose_port(address.clone(),""),
                _ => app.finish_address_options(&address),
            }
        },move |app| app.finish_address_options(&again));
    }

    fn finish_address_options(&self, address: &Address) {
        self.ui.close();
        self.restore_server_text(&address.typed(),"");
    }

    fn choose_protocol(&self, address: Address) {
        let lang = localize::device();
        let at = Protocol::CHOICES.iter().position(|choice| *choice == address.protocol);
        let lines: Vec<_> = Protocol::CHOICES.iter()
            .map(|&choice| json!({"label":choice.label(),"selected":address.protocol == choice})).collect();
        let back = address.clone();
        self.panel(json!({"title":lang.word(Key::LugeSetupProtocol),"lines":lines,"at":at,"resetFocus":true}),
            move |app,n| {
                let Some(&protocol) = Protocol::CHOICES.get(n) else { return };
                app.draw_address_options(Address {protocol,..address.clone()},0);
            },move |app| app.draw_address_options(back.clone(),0));
    }

    fn choose_port(&self, address: Address, error: &str) {
        let lang = localize::device();
        let shown = address.clone();
        let lines = [json!({"label":lang.word(Key::LugeSetupPort),"more":true}),
            json!({"label":lang.word(Key::LugeSetupPortAuto),"selected":address.port.is_none()})];
        self.panel(json!({"title":lang.word(Key::LugeSetupPort),"text":error,"lines":lines,"at":0}),
            move |app,n| match n {
                0 => app.edit_port(address.clone()),
                1 => app.draw_address_options(Address {port:None,..address.clone()},1),
                _ => {}
            },move |app| app.draw_address_options(shown.clone(),1));
    }

    fn edit_port(&self, address: Address) {
        let lang = localize::device();
        let title = lang.word(Key::LugeSetupPort);
        let value = address.port.map(|n| n.to_string()).unwrap_or_default();
        let (yes,no) = (self.clone(),self.clone());
        let old = address.clone();
        let step = self.step();
        self.ui.panel_text(title,title,&value,lang.word(Key::CommonDone),move |typed| {
            if step != yes.step() { return }
            match typed.parse::<u16>() {
                Ok(port) if port > 0 => yes.draw_address_options(Address {port:Some(port),..address.clone()},1),
                _ => yes.choose_port(address.clone(),lang.word(Key::LugeSetupInvalidPort)),
            }
        },Rc::new(move || {
            if step == no.step() { no.choose_port(old.clone(),""); }
        }));
    }

    // For an address the client already accepts: a port written as 0.
    pub(super) fn unusable_port(typed: &str) -> bool { Address::parse(typed).is_none() }

    pub(super) fn confirm_cleartext(&self, typed: &str, url: &str) {
        let lang = localize::device();
        let body = lang.word(Key::LugeSetupCleartextBody).replacen("{address}",url,1);
        let (typed,url) = (typed.to_owned(),url.to_owned());
        let old = typed.clone();
        let owner = self.departure();
        let moving = self.moving();
        self.panel(json!({"title":lang.word(Key::LugeSetupCleartextTitle),"text":body,"at":0,"resetFocus":true,
            "lines":[{"label":lang.word(Key::CommonCancel)},{"label":lang.word(Key::LugeSetupConnect),"danger":true}]}),
            move |app,n| {
                app.ui.close();
                if owner != app.departure() { return }
                if if moving { !app.move_current() } else { app.family_limited() } { return }
                if n != 1 { app.restore_server_text(&typed,""); }
                else if moving { app.replace_address(&url); }
                else { app.probe_server(&typed,&url); }
            },move |app| {
                app.ui.close();
                app.restore_server_text(&old,"");
            });
    }
}
