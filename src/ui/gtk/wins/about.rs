use gtk4 as gtk;

pub fn about_win(mwin: &gtk::ApplicationWindow) {
  let consts = crate::CONSTS.clone();

  let about = kutility::AboutInfo::new(consts.app_name.clone(), consts.version.clone())
    .description("A GUI layer for black_box, the open-source, cross-platform debugger and reverse-engineering library.")
    .app_icon(crate::ICON_BYTES)
    .footer_icon(crate::GHD_ICON_BYTES)
    .link("web-browser-symbolic", "Website", consts.website.clone())
    .link("text-x-generic-symbolic", "Source Code", consts.repo.clone())
    .link("emote-love-symbolic", "Support", consts.patreon_url.clone())
    .link("dialog-warning-symbolic", "Report an Issue", format!("{}/issues", consts.repo.trim_end_matches('/')))
    .copyright(format!("© {}", consts.authors.join(", ")))
    .license("GPL-3.0");

  crate::ui::gtk::toolkit::singleton_window(crate::ui::gtk::toolkit::Tool::About, || kutility::about_window(mwin, &about));
}
