//! The window: what is open, how to get around, and what happens between frames.

use std::{sync::mpsc::Receiver, time::Duration};

use eframe::egui::{
    self, Align2, Key, Modifiers, PointerButton, Rect, Sense, Shape, SystemTheme, Ui, UiBuilder,
    UserAttentionType, ViewportCommand, ViewportInfo, emath::TSTransform, pos2, vec2,
};

use super::{
    Action, Cx, Destination, Request,
    addons::AddonsPage,
    ambient::Ambient,
    bar::{self, Bar},
    browse::BrowsePage,
    catalog::CatalogPage,
    change::{Change, Way},
    discover::DiscoverPage,
    glass::{self, Look, Pane, Slide},
    home::HomePage,
    list::ListPage,
    motion,
    pace::{Pace, Rest},
    page,
    playing::Playing,
    search::SearchPage,
    settings::SettingsPage,
    shelves::Shelves,
    theme::{self, ENTER, TEXT, Type, ease},
    title::TitlePage,
    widgets::{Button, layout},
};
use crate::{
    addon::Manifest,
    images::Images,
    player::Canvas,
    single::{self, Door},
    store::{Folders, Store},
    torrent::Engine,
    work::{Load, Task, Work},
};

/// How often changes are written to disk, in seconds.
const SAVE_EVERY: f64 = 2.0;
const RENEW_AFTER: Duration = Duration::from_secs(3);

pub struct App {
    work: Work,
    store: Store,
    images: Images,
    shelves: Shelves,
    /// Where the user has been. The last one is on the screen.
    history: Vec<Visit>,
    visits: u64,
    bar: Bar,
    ambient: Ambient,
    /// One page making room for another.
    change: Option<Change>,
    query: String,
    toast: Option<Toast>,
    actions: Vec<Action>,
    canvas: Canvas,
    /// What plays now. It takes the whole window.
    playing: Option<Playing>,
    /// What is about to play.
    request: Option<Box<Request>>,
    saving: Option<Task<()>>,
    saved_at: f64,
    /// What later starts of the program were about.
    links: Receiver<String>,
    /// Add-ons change what they deliver, so all of them are asked again at every start.
    renewals: Vec<(String, Load<Manifest>)>,
    /// Whether the window was checked against the size of the screen.
    is_placed: bool,
    /// How much larger everything is because the window is large.
    zoom: f32,
    pace: Pace,
    rest: Rest,
}

struct Visit {
    page: Page,
    number: u64,
    /// When it opened, for the way in.
    since: f64,
}

enum Page {
    Home(HomePage),
    Movies(BrowsePage),
    Shows(BrowsePage),
    Discover(DiscoverPage),
    List(ListPage),
    Catalog(CatalogPage),
    Search(SearchPage),
    Addons(Box<AddonsPage>),
    Settings(SettingsPage),
    Title(Box<TitlePage>),
}

impl Page {
    /// The tab that leads here.
    fn tab(&self) -> Option<Destination> {
        Some(match self {
            Self::Home(_) => Destination::Home,
            Self::Movies(_) => Destination::Movies,
            Self::Shows(_) => Destination::Shows,
            Self::Discover(_) => Destination::Discover,
            Self::List(_) => Destination::List,
            Self::Addons(_) => Destination::Addons(None),
            Self::Settings(_) => Destination::Settings,
            Self::Catalog(_) | Self::Search(_) | Self::Title(_) => return None,
        })
    }
}

struct Toast {
    text: String,
    undo: Option<Action>,
    since: f64,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        folders: &Folders,
        store: Store,
        door: Door,
        link: Option<String>,
    ) -> anyhow::Result<Self> {
        let ctx = &cc.egui_ctx;
        theme::install(ctx);
        glass::install(ctx, cc.gl.as_ref());
        // Dark window frames where the system draws them.
        ctx.send_viewport_cmd(ViewportCommand::SetTheme(SystemTheme::Dark));
        let work = Work::new(ctx, Engine::new(folders.cache.join("torrents")))?;
        let images = Images::new(
            work.spawner.clone(),
            work.client.http().clone(),
            folders.cache.join("pictures"),
        );
        let renewals = store.addons.iter().map(|addon| {
            let (client, url) = (work.client.clone(), addon.url.clone());
            let load = work.spawner.load(async move {
                // What is on the screen goes first.
                tokio::time::sleep(RENEW_AFTER).await;
                client.manifest(&url).await
            });
            (addon.url.clone(), load)
        });
        let mut app = Self {
            renewals: renewals.collect(),
            links: door.listen(ctx.clone()),
            store,
            images,
            work,
            shelves: Shelves::default(),
            history: vec![Visit {
                page: Page::Home(HomePage::default()),
                number: 0,
                since: f64::NEG_INFINITY,
            }],
            visits: 0,
            bar: Bar::default(),
            ambient: Ambient::default(),
            change: None,
            query: String::new(),
            toast: None,
            actions: Vec::new(),
            canvas: Canvas::new(cc),
            playing: None,
            request: None,
            saving: None,
            saved_at: 0.0,
            is_placed: false,
            zoom: 1.0,
            pace: Pace::default(),
            rest: Rest::default(),
        };
        if let Some(link) = link {
            app.go(ctx, Destination::Addons(Some(link)));
        }
        Ok(app)
    }

    fn page(&self) -> &Page {
        &self.history[self.history.len() - 1].page
    }

    /// Which tab the current page belongs to. Titles belong to the one they were opened from.
    fn place(&self) -> Option<Destination> {
        self.history
            .iter()
            .rev()
            .find(|visit| !matches!(visit.page, Page::Title(_) | Page::Catalog(_)))
            .and_then(|visit| visit.page.tab())
    }

    fn go(&mut self, ctx: &egui::Context, destination: Destination) {
        if self.page().tab().as_ref() == Some(&destination) {
            return;
        }
        if matches!(
            (self.page(), &destination),
            (Page::Addons(_), Destination::Addons(_))
        ) {
            self.history.pop();
        }
        // Titles opened from a search keep it, so going back lands on the results.
        if !matches!(destination, Destination::Title { .. }) {
            self.query.clear();
        }
        self.shelves.forget_old();
        let mut cx = Cx {
            work: &self.work,
            store: &mut self.store,
            images: &mut self.images,
            shelves: &mut self.shelves,
            ambient: &mut self.ambient,
            actions: &mut self.actions,
        };
        let page = match destination {
            Destination::Home => {
                // Home is where every way back ends.
                self.history.clear();
                Page::Home(HomePage::default())
            }
            Destination::Movies => Page::Movies(BrowsePage::new("movie")),
            Destination::Shows => Page::Shows(BrowsePage::new("series")),
            Destination::Discover => Page::Discover(DiscoverPage::default()),
            Destination::List => Page::List(ListPage::default()),
            Destination::Addons(link) => Page::Addons(Box::new(AddonsPage::new(&cx, link))),
            Destination::Settings => Page::Settings(SettingsPage::new(&cx)),
            Destination::Catalog {
                addon,
                catalog,
                genre,
            } => Page::Catalog(CatalogPage::new(addon, catalog, genre)),
            Destination::Title { title, play } => {
                let now = ctx.input(|input| input.time);
                Page::Title(Box::new(TitlePage::new(&mut cx, title, play, now)))
            }
        };
        self.open(ctx, page);
    }

    fn open(&mut self, ctx: &egui::Context, page: Page) {
        self.visits += 1;
        self.history.push(Visit {
            page,
            number: self.visits,
            since: ctx.input(|input| input.time),
        });
        // Nobody goes back fifty pages, and each holds on to what it loaded.
        if self.history.len() > 50 {
            self.history.remove(1);
        }
    }

    fn back(&mut self) {
        if self.history.len() > 1 {
            self.history.pop();
        }
        self.query = match self.page() {
            Page::Search(page) => page.query().to_owned(),
            _ => String::new(),
        };
    }

    /// Follows what is typed into the search field.
    fn search(&mut self, ctx: &egui::Context) {
        let query = self.query.trim().to_owned();
        let index = self.history.len() - 1;
        if let Page::Search(page) = &mut self.history[index].page {
            if query.is_empty() {
                self.back();
            } else {
                page.ask(ctx, &query);
            }
        } else if !query.is_empty() {
            let mut page = SearchPage::default();
            page.ask(ctx, &query);
            self.open(ctx, Page::Search(page));
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        let is_typing = ctx.text_edit_focused();
        let popup = egui::Popup::is_any_open(ctx);
        let (search, back) = ctx.input_mut(|input| {
            // The character and not the key, which is somewhere else on many keyboards. It is
            // taken out, or it would end up in the field as well.
            let events = input.events.len();
            input.events.retain(|event| {
                is_typing || !matches!(event, egui::Event::Text(text) if text == "/")
            });
            let slash = input.events.len() < events;
            let search = slash || input.consume_key(Modifiers::COMMAND, Key::K);
            let back = input.pointer.button_pressed(PointerButton::Extra1)
                || input.consume_key(Modifiers::ALT, Key::ArrowLeft)
                || (!is_typing && !popup && input.key_pressed(Key::Escape));
            (search, back)
        });
        if search {
            self.bar.search(ctx);
        }
        if back {
            // After this frame, so the page is still there to slide away.
            self.actions.push(Action::Back);
        }
    }

    /// Reacts to other starts of the program, which may have brought a link.
    fn visitors(&mut self, ctx: &egui::Context) {
        while let Ok(link) = self.links.try_recv() {
            if link == single::QUIT {
                ctx.send_viewport_cmd(ViewportCommand::Close);
                return;
            }
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            // Some systems do not let a window come forward by itself.
            let kind = UserAttentionType::Informational;
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(kind));
            if link.is_empty() {
                continue;
            }
            if self.playing.is_none() {
                self.actions
                    .push(Action::Go(Destination::Addons(Some(link))));
            } else {
                self.go(ctx, Destination::Addons(Some(link)));
                let text = "The new add-on waits until you are done here";
                self.say(ctx, text.to_owned(), None);
            }
        }
    }

    /// Large windows show everything larger. What the user zoomed with the keyboard stays.
    fn zoom(&mut self, ctx: &egui::Context) {
        let zoom = ctx.zoom_factor();
        let wanted = page::zoom(ctx.viewport_rect().size() * zoom);
        if (wanted - self.zoom).abs() > 0.01 {
            ctx.set_zoom_factor(zoom / self.zoom * wanted);
            self.zoom = wanted;
        }
    }

    /// Makes the window fit on the screen, and keeps in mind how it was left.
    fn window(&mut self, ctx: &egui::Context) {
        let view = ctx.input(|input| input.viewport().clone());
        if !self.is_placed {
            self.is_placed = true;
            // Not every system listens to that while the window is being made.
            if self.store.settings.is_maximized || is_tight(&view) {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(true));
            }
            return;
        }
        let is_elsewhere = view.minimized == Some(true) || view.fullscreen == Some(true);
        if let Some(is_maximized) = view.maximized
            && !is_elsewhere
        {
            self.store
                .configure(|settings| settings.is_maximized = is_maximized);
        }
    }

    fn renew(&mut self) {
        self.renewals.retain_mut(|(url, load)| {
            if !load.check() {
                return load.is_waiting();
            }
            // Those that do not answer stay as they are.
            if let Load::Ready(manifest) = load
                && self.store.refresh_addon(url, std::mem::take(manifest))
            {
                self.shelves.forget(url);
            }
            false
        });
    }

    fn act(&mut self, ctx: &egui::Context) {
        for action in std::mem::take(&mut self.actions) {
            self.run(ctx, action);
            ctx.request_repaint();
        }
    }

    fn run(&mut self, ctx: &egui::Context, action: Action) {
        match action {
            Action::Go(destination) => self.go(ctx, destination),
            Action::Back => self.back(),
            Action::Save(title) => {
                let name = title.name.clone();
                let undo = Action::Save(title.clone());
                let text = if self.store.toggle_saved(title) {
                    format!("Added {name} to My List")
                } else {
                    format!("Removed {name} from My List")
                };
                self.say(ctx, text, Some(undo));
            }
            Action::Enlist(list, title) => {
                let name = title.name.clone();
                let undo = Action::Enlist(list.clone(), title.clone());
                let text = if self.store.toggle_in(&list, title) {
                    format!("Added {name} to {list}")
                } else {
                    format!("Removed {name} from {list}")
                };
                self.say(ctx, text, Some(undo));
            }
            Action::Dismiss(title) => self.store.dismiss_unfinished(&title),
            Action::Play(request) => self.request = Some(request),
            Action::Remove(url) => {
                if let Some((index, addon)) = self.store.remove_addon(&url) {
                    let text = format!("Removed {}", addon.manifest.name);
                    self.shelves.forget(&url);
                    self.say(ctx, text, Some(Action::Restore(index, Box::new(addon))));
                }
            }
            Action::Restore(index, addon) => self.store.restore_addon(index, *addon),
            Action::RemoveList(name) => {
                if let Some((index, list)) = self.store.remove_list(&name) {
                    let undo = Action::RestoreList(index, Box::new(list));
                    self.say(ctx, format!("Removed {name}"), Some(undo));
                }
            }
            Action::RestoreList(index, list) => self.store.restore_list(index, *list),
            Action::Say(text, undo) => self.say(ctx, text, undo.map(|undo| *undo)),
        }
    }

    fn say(&mut self, ctx: &egui::Context, text: String, undo: Option<Action>) {
        self.toast = Some(Toast {
            text,
            undo,
            since: ctx.input(|input| input.time),
        });
    }

    fn save(&mut self, ctx: &egui::Context) {
        if let Some(saving) = &mut self.saving
            && saving.check().is_some()
        {
            self.saving = None;
        }
        if !self.store.has_changes() || self.saving.is_some() {
            return;
        }
        let time = ctx.input(|input| input.time);
        let wait = self.saved_at + SAVE_EVERY - time;
        if wait > 0.0 {
            ctx.request_repaint_after_secs(wait as f32);
            return;
        }
        self.saved_at = time;
        match self.store.take_changes() {
            Ok(drafts) => {
                self.saving = Some(self.work.spawner.start(async move {
                    let _ = tokio::task::spawn_blocking(move || {
                        for draft in drafts {
                            if let Err(err) = draft.write() {
                                tracing::error!("{err:#}");
                            }
                        }
                    })
                    .await;
                }));
            }
            Err(err) => tracing::error!("{err:#}"),
        }
    }

    fn page_on_screen(&mut self, ui: &mut Ui, window: Rect) {
        let index = self.history.len() - 1;
        let visit = &mut self.history[index];
        // Pages come in by themselves where they cannot slide.
        let entered = if glass::works(ui.ctx()) {
            1.0
        } else {
            let age = ui.input(|input| input.time) - visit.since;
            #[expect(clippy::cast_possible_truncation, reason = "a short time")]
            let entered = ease((age / f64::from(ENTER)).min(1.0) as f32);
            entered
        };
        if entered < 1.0 {
            ui.ctx().request_repaint();
        }
        let mut cx = Cx {
            work: &self.work,
            store: &mut self.store,
            images: &mut self.images,
            shelves: &mut self.shelves,
            ambient: &mut self.ambient,
            actions: &mut self.actions,
        };
        let builder = UiBuilder::new()
            .id_salt(("page", visit.number))
            .max_rect(window);
        ui.scope_builder(builder, |ui| {
            ui.set_clip_rect(window);
            ui.multiply_opacity(entered);
            let rise = TSTransform::from_translation(vec2(0.0, 8.0 * (1.0 - entered)));
            ui.with_visual_transform(rise, |ui| match &mut visit.page {
                Page::Home(page) => page.show(ui, &mut cx),
                Page::Movies(page) | Page::Shows(page) => page.show(ui, &mut cx),
                Page::Discover(page) => page.show(ui, &mut cx),
                Page::List(page) => page.show(ui, &mut cx),
                Page::Catalog(page) => page.show(ui, &mut cx),
                Page::Search(page) => page.show(ui, &mut cx),
                Page::Title(page) => page.show(ui, &mut cx),
                Page::Addons(page) => page.show(ui, &mut cx),
                Page::Settings(page) => page.show(ui, &mut cx),
            });
        });
    }

    /// How the current page takes the place of the one before.
    fn way(&self, last: Option<&Destination>, is_new: bool) -> Way {
        let tab = self.page().tab();
        let positions = last
            .and_then(bar::position)
            .zip(tab.as_ref().and_then(bar::position));
        match positions {
            Some((from, to)) if to > from => Way::Right,
            Some((from, to)) if to < from => Way::Left,
            _ if is_new => Way::In,
            _ => Way::Out,
        }
    }

    /// Shows the player instead of everything else.
    fn play(&mut self, ui: &mut Ui) {
        let mut cx = Cx {
            work: &self.work,
            store: &mut self.store,
            images: &mut self.images,
            shelves: &mut self.shelves,
            ambient: &mut self.ambient,
            actions: &mut self.actions,
        };
        if let Some(request) = self.request.take() {
            // Nobody sees the pages below any more, so they are where they belong.
            if self.change.take().is_some() {
                ui.painter().add(glass::put_away(ui.ctx()));
            }
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Title(request.title.name.clone()));
            self.playing = Some(Playing::new(ui, &mut cx, &self.canvas, *request));
        }
        let Some(playing) = &mut self.playing else {
            return;
        };
        if playing.show(ui, &mut cx, &self.canvas)
            && let Some(playing) = self.playing.take()
        {
            playing.close(ui, &mut cx);
            // What it says is about the player.
            self.toast = None;
            ui.ctx()
                .send_viewport_cmd(ViewportCommand::Title("sonion".to_owned()));
            ui.ctx().request_repaint();
        }
        self.toast(ui);
    }

    fn toast(&mut self, ui: &mut Ui) {
        const STAY: f64 = 6.0;
        let Some(toast) = &self.toast else { return };
        let time = ui.input(|input| input.time);
        let age = time - toast.since;
        if age > STAY {
            self.toast = None;
            return;
        }
        #[expect(clippy::cast_possible_truncation, reason = "seconds")]
        let (coming, going) = (
            ease((age / f64::from(ENTER)) as f32),
            ease(((STAY - age) / f64::from(ENTER)) as f32),
        );
        let opacity = coming.min(going);
        ui.ctx().request_repaint_after_secs(if opacity < 1.0 {
            0.0
        } else {
            #[expect(clippy::cast_possible_truncation, reason = "seconds")]
            let rest = (STAY - age) as f32 - ENTER;
            rest.max(0.0)
        });

        let screen = ui.max_rect();
        // Above the controls of the player.
        let kept_free = page::take_kept_free(ui.ctx());
        let up = if self.playing.is_some() {
            112.0
        } else {
            24.0 + kept_free
        };
        let mut undo = false;
        egui::Area::new(egui::Id::unique("toast"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, 8.0 * (1.0 - opacity) - up))
            .constrain_to(screen)
            .show(ui.ctx(), |ui| {
                ui.set_opacity(opacity);
                let pane = ui.painter().add(Shape::Noop);
                let inner = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            let galley = layout(ui, &toast.text, Type::BODY, TEXT, 420.0, 1);
                            let (rect, _) = ui.allocate_exact_size(
                                vec2(galley.size().x, theme::CONTROL),
                                Sense::hover(),
                            );
                            let top = rect.center().y - galley.size().y / 2.0;
                            ui.painter().galley(pos2(rect.left(), top), galley, TEXT);
                            ui.add_space(8.0);
                            if toast.undo.is_some() {
                                undo = ui.add(Button::quiet("Undo")).clicked();
                            }
                        });
                    });
                let rect = inner.response.rect;
                let glass = Pane::new(rect, rect.height() / 2.0);
                let shape = glass::shape(ui.ctx(), &[glass], Look::SHEET, opacity);
                ui.painter().set(pane, shape);
            });
        if undo
            && let Some(toast) = self.toast.take()
            && let Some(action) = toast.undo
        {
            self.run(ui.ctx(), action);
            self.toast = None;
        }
    }
}

/// Whether the window would reach below the edge of the screen, where the controls of the player
/// are. Its own title bar and the bar of the system take room as well, and it may not start at the
/// very top.
fn is_tight(view: &ViewportInfo) -> bool {
    const BARS: f32 = 148.0;
    let (Some(window), Some(screen)) = (view.inner_rect, view.monitor_size) else {
        return false;
    };
    window.width() >= screen.x || window.height() + BARS > screen.y
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pace.wait(ctx);
        let is_busy = self.playing.is_some() || self.change.is_some() || self.images.is_busy();
        self.rest.check(ctx, is_busy);
        self.visitors(ctx);
        self.zoom(ctx);
        self.window(ctx);
        self.renew();
        self.save(ctx);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.images.next_frame(ui.input(|input| input.time));
        if self.playing.is_some() || self.request.is_some() {
            self.play(ui);
            return;
        }
        self.shortcuts(ui.ctx());

        let ctx = ui.ctx().clone();
        let window = ui.max_rect();
        let place = self.place();
        let has_back = matches!(self.page(), Page::Title(_) | Page::Catalog(_));
        // It lies above the pages, but comes first for the keyboard.
        let typed = self.bar.show(
            &ctx,
            window,
            place.as_ref().filter(|_| self.query.is_empty()),
            has_back,
            &mut self.query,
            &mut self.actions,
        );
        self.ambient.show(ui.painter(), window, &mut self.images);
        let slides = self.change.as_mut().map(|change| {
            change.go_on(motion::step(&ctx));
            ctx.request_repaint();
            (change.sheet, change.slides(window.size()))
        });

        let shown = self.history[self.history.len() - 1].number;
        let before = ui.painter().add(Shape::Noop);
        self.page_on_screen(ui, window);
        let after = ui.painter().add(Shape::Noop);

        let last = self.place();
        self.act(&ctx);
        if typed {
            self.search(&ctx);
        }
        let now = self.history[self.history.len() - 1].number;
        let has_changed = now != shown && glass::works(&ctx);
        match (slides, has_changed) {
            (Some((sheet, slides)), _) => {
                ui.painter().set(before, glass::begin(&ctx, sheet));
                ui.painter().set(after, glass::end(&ctx, slides));
            }
            // The page as it is now, to have something that can slide away.
            (None, true) => {
                ui.painter().set(before, glass::begin(&ctx, 0));
                ui.painter()
                    .set(after, glass::end(&ctx, vec![Slide::still(0)]));
            }
            (None, false) => {}
        }
        if has_changed {
            let way = self.way(last.as_ref(), now > shown);
            self.change = Some(Change::new(self.change.take(), way, window.size()));
            ctx.request_repaint();
        } else if self.change.as_ref().is_some_and(Change::is_over) {
            self.change = None;
            ui.painter().add(glass::put_away(&ctx));
        }
        self.toast(ui);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(mut playing) = self.playing.take() {
            let mut cx = Cx {
                work: &self.work,
                store: &mut self.store,
                images: &mut self.images,
                shelves: &mut self.shelves,
                ambient: &mut self.ambient,
                actions: &mut self.actions,
            };
            if let Some(torrent) = playing.leave(&mut cx) {
                // Stops cleanly, so nothing is left half written.
                let keep = u64::from(self.store.settings.cache_gigabytes) * 1_000_000_000;
                self.work.finish(self.work.engine.close(&torrent, keep));
            }
        }
        // Or an older state could still overwrite this one.
        if let Some(saving) = self.saving.take() {
            self.work.finish(saving.wait());
        }
        match self.store.take_changes() {
            Ok(drafts) => {
                for draft in drafts {
                    if let Err(err) = draft.write() {
                        tracing::error!("{err:#}");
                    }
                }
            }
            Err(err) => tracing::error!("{err:#}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_screens_get_a_maximized_window() {
        let tight = |width, height| {
            let window = Rect::from_min_size(pos2(80.0, 80.0), vec2(1280.0, 800.0));
            is_tight(&ViewportInfo {
                inner_rect: Some(window),
                monitor_size: Some(vec2(width, height)),
                ..ViewportInfo::default()
            })
        };
        assert!(tight(1366.0, 768.0));
        // Full HD at 125%, as laptops are set up.
        assert!(tight(1536.0, 864.0));
        assert!(!tight(1920.0, 1080.0));
        assert!(!is_tight(&ViewportInfo::default()));
    }
}
