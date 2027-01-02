//! The user's own cloud storage: the guides to connect it and to get links that
//! never expire, and the questions about it.

mod guide;
mod providers;

use std::sync::{Arc, OnceLock};
use std::thread;

use egui::{Id, ScrollArea, Ui, Vec2};
use rewarp::cloud::{self, Place, Problem, Public, Storage};
use rewarp::config::CloudSettings;
use rewarp::ui_kit::theme::space;
use rewarp::ui_kit::{icons, modal, ConfirmDialog, DialogOutcome};
use rewarp::updater::open_url;
use rewarp::win32::copy_text_to_clipboard;

use crate::state::RewarpUiState;
use crate::ui::tr;
use guide::{Ground, Pressed};
use providers::{Does, Field, Provider, Step};

/// What the pages remember about it.
#[derive(Default)]
pub struct Cloud {
    form: Form,
    /// The guide is open in a window. The one to a storage is on its page in the
    /// settings as well.
    open: bool,
    /// Waiting for a yes.
    disconnect: bool,
    remove: Option<Vec<i64>>,
}

/// What a guide leads to.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Guide {
    #[default]
    Storage,
    /// Links that never expire.
    Links,
}

impl Guide {
    /// What the main button says.
    fn go(self, busy: bool) -> &'static str {
        match (self, busy) {
            (Self::Storage, false) => "Connect",
            (Self::Storage, true) => "Connecting…",
            (Self::Links, false) => "Save",
            (Self::Links, true) => "Checking…",
        }
    }
}

/// What has turned out to work.
#[derive(Debug, Clone, PartialEq)]
enum Found {
    Storage(Place),
    /// Everybody can open the files at this address.
    Links(String),
}

/// What was typed. It stays when the window is closed: people look things up on
/// the page of their provider.
#[derive(Default)]
struct Form {
    guide: Guide,
    provider: Provider,
    endpoint: String,
    bucket: String,
    key_id: String,
    secret: String,
    public: String,
    /// Whether it works, once that is known.
    asked: Option<Arc<OnceLock<Result<Found, Problem>>>>,
    problem: Option<Problem>,
}

impl Form {
    fn of(cloud: &CloudSettings) -> Self {
        Self {
            provider: Provider::of(&cloud.address),
            endpoint: cloud.address.clone(),
            bucket: cloud.bucket.clone(),
            key_id: cloud.key_id.clone(),
            ..Self::default()
        }
    }

    /// For links that never expire. Most storages have an address for that.
    fn for_links(cloud: &CloudSettings) -> Self {
        let mut public = cloud.public_address.clone();
        if public.is_empty() {
            public = cloud::place(cloud).ok().and_then(|place| place.public_address()).unwrap_or_default();
        }
        Self { guide: Guide::Links, provider: Provider::of(&cloud.address), public, ..Self::default() }
    }

    fn steps(&self) -> &'static [Step] {
        match self.guide {
            Guide::Storage => self.provider.steps(),
            Guide::Links => self.provider.link_steps(),
        }
    }

    /// Not for links: what is filled in there says nothing about the bucket.
    fn shows_ticks(&self) -> bool {
        self.guide == Guide::Storage
    }

    fn value(&mut self, field: Field) -> &mut String {
        match field {
            Field::Bucket => &mut self.bucket,
            Field::Endpoint => &mut self.endpoint,
            Field::KeyId => &mut self.key_id,
            Field::Secret => &mut self.secret,
            Field::Public => &mut self.public,
        }
    }

    fn has(&self, field: Field) -> bool {
        let value = match field {
            Field::Bucket => &self.bucket,
            Field::Endpoint => &self.endpoint,
            Field::KeyId => &self.key_id,
            Field::Secret => &self.secret,
            Field::Public => &self.public,
        };
        !value.trim().is_empty()
    }

    fn is_enough(&self) -> bool {
        self.steps().iter().flat_map(|step| step.fields).all(|field| self.has(*field))
    }

    /// Where to connect to. One of this provider that is known already stays.
    fn address(&self) -> &str {
        match self.provider.endpoint() {
            Some(usual) if Provider::of(&self.endpoint) != self.provider => usual,
            _ => &self.endpoint,
        }
    }
}

impl Cloud {
    pub fn is_open(&self) -> bool {
        self.open || self.disconnect || self.remove.is_some()
    }

    /// Opens the guide in a window, to connect a storage or to change it.
    pub fn connect(&mut self, now: &CloudSettings) {
        if now.is_connected() {
            self.form = Form::of(now);
        }
        (self.open, self.form.problem) = (true, None);
    }

    /// Opens the guide to links that never expire.
    pub fn set_up_links(&mut self, now: &CloudSettings) {
        (self.form, self.open) = (Form::for_links(now), true);
    }

    pub fn ask_to_disconnect(&mut self) {
        self.disconnect = true;
    }

    pub fn ask_to_remove(&mut self, clips: Vec<i64>) {
        self.remove = Some(clips);
    }
}

/// Which provider it is, or the server of somebody's own.
pub(super) fn name_of(cloud: &CloudSettings) -> String {
    match Provider::of(&cloud.address) {
        Provider::Other => cloud.address.split_once("://").map_or(cloud.address.as_str(), |(_, server)| server).to_owned(),
        known => known.name().to_owned(),
    }
}

/// The guide on its page in the settings.
pub(super) fn on_page(ui: &mut Ui, state: &mut RewarpUiState, now: f64) {
    guide::tiles(ui, Ground::Page, &mut state.pages.cloud.form);
    ui.add_space(space::LG);
    let mut pressed = Pressed::Nothing;
    super::settings::plain_card(ui, |ui| {
        pressed = steps_and_foot(ui, Ground::Page, &mut state.pages.cloud.form);
        ui.add_space(space::LG);
    });
    act(ui.ctx(), state, pressed, now);
}

fn steps_and_foot(ui: &mut Ui, on: Ground, form: &mut Form) -> Pressed {
    let above = guide::steps(ui, on, form);
    ui.add_space(on.pad());
    match (above, guide::foot(ui, on, form)) {
        (Pressed::Go, Pressed::Nothing) if form.asked.is_some() || !form.is_enough() => Pressed::Nothing,
        (above, Pressed::Nothing) => above,
        (_, below) => below,
    }
}

fn act(ctx: &egui::Context, state: &mut RewarpUiState, pressed: Pressed, now: f64) {
    match pressed {
        Pressed::Nothing => {}
        Pressed::Step(Does::Open(page)) => open_url(page),
        Pressed::Step(Does::CopyPolicy) => {
            if copy_text_to_clipboard(&cloud::amazon_policy(&state.snapshot.config.cloud)) {
                state.banner = Some((tr("Policy copied").to_owned(), now));
            }
        }
        Pressed::Go => ask(ctx, state),
        // An answer on its way does not count any more.
        Pressed::Cancel => (state.pages.cloud.open, state.pages.cloud.form.asked) = (false, None),
    }
}

pub(in crate::ui) fn render(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    take_answer(state, now);
    if state.pages.cloud.disconnect {
        let answer = ConfirmDialog::new("cloud_disconnect", tr("Disconnect your cloud storage?"), tr("Your uploaded clips stay there. To connect again you need your keys."))
            .confirm(tr("Disconnect"))
            .cancel(tr("Cancel"))
            .destructive()
            .show(ctx);
        state.pages.cloud.disconnect = answer == DialogOutcome::Open;
        if answer == DialogOutcome::Confirmed {
            disconnect(state, now);
        }
    }
    if let Some(clips) = state.pages.cloud.remove.take() {
        let title = if clips.len() == 1 { "Remove this clip from your cloud storage?" } else { "Remove these clips from your cloud storage?" };
        let answer = ConfirmDialog::new("cloud_remove", tr(title), tr("Links to them stop working. The clips stay on this PC."))
            .confirm(tr("Remove"))
            .cancel(tr("Cancel"))
            .destructive()
            .show(ctx);
        match answer {
            DialogOutcome::Confirmed => state.remove_from_cloud(&clips),
            DialogOutcome::Open => state.pages.cloud.remove = Some(clips),
            DialogOutcome::Cancelled | DialogOutcome::Other => {}
        }
    }
    if state.pages.cloud.open {
        window(ctx, state, now);
    }
}

fn window(ctx: &egui::Context, state: &mut RewarpUiState, now: f64) {
    let form = &mut state.pages.cloud.form;
    let busy = form.asked.is_some();
    // Only in the smallest windows it has to scroll.
    let most = ctx.screen_rect().height() - space::MD * 2.0 - space::XL * 2.0;
    let (pressed, dismissed) = modal(ctx, Id::new("cloud_guide"), 720.0, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ScrollArea::vertical().max_height(most).min_scrolled_height(most).show(ui, |ui| {
            match form.guide {
                Guide::Storage => {
                    super::send_logs::head(ui, icons::CLOUD, tr("Cloud storage"), tr(ABOUT));
                    ui.add_space(space::LG);
                    guide::tiles(ui, Ground::Window, form);
                }
                Guide::Links => super::send_logs::head(ui, icons::LINK, tr("Links that never expire"), tr("Everyone who has a link can open the clip.")),
            }
            ui.add_space(space::XS);
            steps_and_foot(ui, Ground::Window, form)
        })
        .inner
    });
    let pressed = if dismissed && !busy && pressed == Pressed::Nothing { Pressed::Cancel } else { pressed };
    act(ctx, state, pressed, now);
}

/// Under the title, wherever the guide is.
pub(super) const ABOUT: &str = "Upload your clips and share them with a link.";

/// Tries out on another thread whether it works.
fn ask(ctx: &egui::Context, state: &mut RewarpUiState) {
    let settings = state.snapshot.config.cloud.clone();
    let form = &mut state.pages.cloud.form;
    let answer = Arc::new(OnceLock::new());
    (form.asked, form.problem) = (Some(answer.clone()), None);
    let guide = form.guide;
    let typed = [form.address(), &form.bucket, &form.key_id, &form.secret, &form.public].map(|text| text.trim().to_owned());
    let ctx = ctx.clone();
    thread::spawn(move || {
        let result = match guide {
            Guide::Storage => try_storage(&settings, &typed, || Arc::strong_count(&answer) > 1),
            Guide::Links => try_links(&settings, &typed[4]),
        };
        let _ = answer.set(result);
        ctx.request_repaint();
    });
}

/// Windows keeps the secret key when it works, unless nobody waits for it any
/// more.
fn try_storage(settings: &CloudSettings, [address, bucket, key_id, secret, _]: &[String; 5], wanted: impl Fn() -> bool) -> Result<Found, Problem> {
    let mut storage = Storage::new(Place::read(address, bucket)?, key_id, secret);
    storage.check(&settings.folder)?;
    if wanted() {
        cloud::keep_secret(key_id, secret).map_err(Problem::Said)?;
    }
    Ok(Found::Storage(storage.place().clone()))
}

fn try_links(settings: &CloudSettings, address: &str) -> Result<Found, Problem> {
    let address = Public::read(address).map_err(|_| Problem::Said("This is not an address.".into()))?;
    cloud::open(settings)?.check_public(&settings.folder, &address)?;
    Ok(Found::Links(address.address()))
}

fn take_answer(state: &mut RewarpUiState, now: f64) {
    let form = &mut state.pages.cloud.form;
    let Some(result) = form.asked.as_ref().and_then(|asked| asked.get()).cloned() else { return };
    form.asked = None;
    let found = match result {
        Ok(found) => found,
        Err(why) => {
            rewarp::log::warn("cloud", &format!("not connected: {}", why.for_log()));
            form.problem = Some(why);
            return;
        }
    };
    let key_id = form.key_id.trim().to_owned();
    (state.pages.cloud.form, state.pages.cloud.open) = (Form::default(), false);
    let settings = &mut state.snapshot.config.cloud;
    let words = match found {
        Found::Storage(place) => {
            use_place(settings, &place, key_id, rewarp::win32::unix_time());
            "Cloud storage connected"
        }
        Found::Links(address) => {
            settings.public_address = address;
            "Your links never expire now"
        }
    };
    state.send_settings(now);
    state.banner = Some((tr(words).to_owned(), now));
}

/// Takes a storage over into the settings. Another one than before has another
/// public address, and does not get the clips that were new for the old one.
fn use_place(cloud: &mut CloudSettings, place: &Place, key_id: String, now: i64) {
    if cloud::place(cloud).is_ok_and(|before| before.id() != place.id()) {
        cloud.public_address.clear();
        if cloud.new_clips_from > 0 {
            cloud.new_clips_from = now;
        }
    }
    cloud.address = place.address();
    cloud.region.clone_from(&place.region);
    cloud.bucket.clone_from(&place.bucket);
    cloud.key_id = key_id;
}

fn disconnect(state: &mut RewarpUiState, now: f64) {
    state.uploads.stop_everything();
    state.snapshot.config.cloud = CloudSettings::default();
    state.send_settings(now);
    state.pages.cloud.form = Form::default();
    thread::spawn(cloud::forget_secret);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_storage_is_taken_over() {
        let mut cloud = CloudSettings::default();
        let mut place = Place::read("s3.amazonaws.com", "clips").unwrap();
        use_place(&mut cloud, &place, "AK".into(), 50);
        assert!(cloud.is_connected());
        assert_eq!(cloud::place(&cloud).as_ref(), Ok(&place));

        // Only the keys are new.
        cloud.new_clips_from = 40;
        cloud.public_address = "https://clips.example.com".into();
        use_place(&mut cloud, &place, "AK2".into(), 60);
        assert_eq!((cloud.key_id.as_str(), cloud.new_clips_from, cloud.public_address.is_empty()), ("AK2", 40, false));

        place.bucket = "other".into();
        use_place(&mut cloud, &place, "AK2".into(), 70);
        assert_eq!((cloud.bucket.as_str(), cloud.new_clips_from, cloud.public_address.is_empty()), ("other", 70, true));
        assert_eq!(cloud.folder, "Rewarp");
    }

    #[test]
    fn what_was_typed_stays_until_it_is_connected() {
        let mut page = Cloud::default();
        page.form.bucket = "clips".into();
        page.connect(&CloudSettings::default());
        assert!(page.is_open() && page.form.bucket == "clips");
        let connected = CloudSettings { address: "https://s3.eu-west-1.amazonaws.com".into(), bucket: "mine".into(), key_id: "AK".into(), ..Default::default() };
        page.connect(&connected);
        assert_eq!((page.form.provider, page.form.bucket.as_str(), page.form.key_id.as_str(), page.form.secret.as_str()), (Provider::Amazon, "mine", "AK", ""));
        assert!(!page.form.is_enough(), "Windows does not show the secret key");
        page.form.secret = "x".into();
        assert!(page.form.is_enough());
    }

    #[test]
    fn where_to_connect_to() {
        let mut form = Form { provider: Provider::Amazon, ..Form::default() };
        assert_eq!(form.address(), "s3.amazonaws.com", "nobody has to look it up");
        form.endpoint = "https://s3.eu-west-1.amazonaws.com".into();
        assert_eq!(form.address(), "https://s3.eu-west-1.amazonaws.com");
        // Left over from another tile.
        form.endpoint = "s3.us-east-005.backblazeb2.com".into();
        assert_eq!(form.address(), "s3.amazonaws.com");
        form.provider = Provider::Other;
        assert_eq!(form.address(), "s3.us-east-005.backblazeb2.com", "whatever was typed");
    }

    #[test]
    fn what_it_is_called() {
        let name = |address: &str| name_of(&CloudSettings { address: address.into(), ..Default::default() });
        assert_eq!(name("https://1a.r2.cloudflarestorage.com"), "Cloudflare R2");
        assert_eq!(name("http://192.168.1.20:9000"), "192.168.1.20:9000");
    }
}
