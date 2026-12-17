use super::*;

#[test]
fn scaled_display_menu_accepts_physical_clicks_and_keeps_legacy_factor() -> Result<()> {
    use crate::ui::ScaleChoice;
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    form.page = 3;
    form.options_tab = 1;
    let draw = |form: &mut Form, ui: &mut Ui| {
        ui.begin([1289, 992]);
        ui.scale = ScaleChoice::Windows.resolve(1.5);
        form.draw(ui, 859, 661)
    };
    let click = |form: &mut Form, ui: &Ui, id: Hit| -> Result<()> {
        let rect = form
            .widgets
            .hits
            .iter()
            .find_map(|(r, h)| (*h == id).then_some(*r))
            .context("missing scale control")?;
        let [x, y, w, h] = ui.scale.rect(rect);
        let [mx, my] = ui.scale.pointer([(x + w / 2) as f64, (y + h / 2) as f64]);
        form.click(mx, my, false);
        Ok(())
    };
    draw(&mut form, &mut ui)?;
    let index = form
        .fields
        .iter()
        .position(|f| f.key == "uiscalefactor")
        .context("scale setting")?;
    for (value, choice) in [(5, ScaleChoice::Percent(125)), (0, ScaleChoice::Windows)] {
        click(&mut form, &ui, Hit::Setting(index))?;
        draw(&mut form, &mut ui)?;
        click(&mut form, &ui, Hit::Choice(value))?;
        assert_eq!(ScaleChoice::read(&form.options), choice);
        assert_eq!(form.options.get("display", "uiscalefactor"), Some("1"));
        draw(&mut form, &mut ui)?;
    }
    Ok(())
}

#[test]
fn options_tabs_expose_each_scalar_from_reference_serializer() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    let mut visible = std::collections::BTreeSet::new();
    form.page = 3;
    for tab in 0..4 {
        form.options_tab = tab;
        ui.begin([859, 661]);
        form.draw(&mut ui, 859, 661)?;
        for &(r, hit) in &form.widgets.hits {
            if let Hit::Setting(i) = hit {
                assert!(r[1] + r[3] < 629, "clipped field {i}");
                visible.insert(i);
            }
        }
    }
    assert_eq!(visible.len(), form.fields.len());
    let mut settings = Options::default();
    for index in visible {
        form.popup = Some(Hit::Setting(index));
        form.choose(0)?;
    }
    let src = fs::read_to_string(asset().join("../source/OpenBVE/System/Options.cs"))?;
    let mut section = "";
    for row in src
        .lines()
        .filter_map(|s| s.trim().strip_prefix("Builder.AppendLine(\""))
    {
        if let Some(header) = row.strip_prefix('[').and_then(|t| t.split_once(']')) {
            section = header.0;
        }
        if let Some((key, _)) = row.split_once(" = \"")
            && section != "folders"
        {
            let val = form
                .options
                .get(section, key)
                .with_context(|| format!("missing [{section}] {key}"))?;
            settings.set(section, key, val)?;
            assert_eq!(settings.get(section, key), Some(val));
        }
    }
    Ok(())
}

#[test]
fn missing_content_on_first_launch_keeps_details_hidden() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    for pane in &mut form.panes {
        pane.scan_error = "missing folder".to_owned();
        pane.loading = false;
    }
    ui.begin([859, 661]);
    form.draw(&mut ui, 859, 661)?;
    assert_eq!(form.details, [[0; 4]; 2]);
    assert!(form.panes.iter().all(|p| !p.scan_error.is_empty()));
    Ok(())
}

#[test]
fn runtime_sidebar_and_train_default_tab_match_formmain() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    let draw = |form: &mut Form, ui: &mut Ui| {
        ui.begin([859, 661]);
        form.draw(ui, 859, 661)
    };
    let hit = |form: &Form, id: Hit| {
        form.widgets
            .hits
            .iter()
            .find_map(|(r, h)| (*h == id).then_some(*r))
            .context("missing control")
    };
    draw(&mut form, &mut ui)?;
    assert!(form.review.is_empty() == hit(&form, Hit::Page(1)).is_err());
    for i in 0..SECTIONS.len() {
        if i == 1 && form.review.is_empty() {
            continue;
        }
        assert_eq!(hit(&form, Hit::Page(i))?, [8, 176 + 32 * i as i32, 144, 26]);
    }
    assert_eq!(hit(&form, Hit::Close)?, [8, 629, 144, 26]);
    assert_eq!(form.lists[0][2], form.lists[1][2]);
    assert!(hit(&form, Hit::Detail(0, 0)).is_err());
    assert!(hit(&form, Hit::Detail(1, 0)).is_err());
    assert!(hit(&form, Hit::Browser(0, 2)).is_err());
    form.panes[0].selected = Some(form.panes[0].root.join("Harbour.csv"));
    form.panes[0].detail = Some(Default::default());
    draw(&mut form, &mut ui)?;
    let settings = hit(&form, Hit::Detail(0, 4))?;
    assert!(hit(&form, Hit::Detail(1, 0)).is_err());
    assert!(hit(&form, Hit::Detail(0, 2))?[0] < hit(&form, Hit::Detail(0, 3))?[0]);
    form.click(settings[0] + 2, settings[1] + 4, false);
    draw(&mut form, &mut ui)?;
    assert!(hit(&form, Hit::Browser(0, 2)).is_ok());
    assert!(hit(&form, Hit::Encoding(0, 3)).is_ok());
    assert!(hit(&form, Hit::UseDefault).is_err());
    let tab = hit(&form, Hit::Browser(1, 3))?;
    form.click(tab[0] + 1, tab[1] + 1, false);
    draw(&mut form, &mut ui)?;
    let check = hit(&form, Hit::UseDefault)?;
    assert!(form.default_train);
    form.click(check[0] + 2, check[1] + 8, false);
    assert!(!form.default_train);
    assert_eq!(form.lists[1], [0; 4]);
    Ok(())
}

#[test]
fn modes_encodings_and_adapter_map_to_classic_sections() -> Result<()> {
    let mut f = Form::new(Options::default(), Controls::default())?;
    f.popup = Some(Hit::Mode);
    f.choose(2)?;
    assert_eq!(f.options.get("simulation", "mode"), Some("Developer"));
    f.popup = Some(Hit::Browser(0, 2));
    f.choose(3)?;
    assert_eq!(f.options.get("encoding", "route"), Some("Big5"));
    assert_eq!(f.panes[1].encoding, 0);
    let mut ui = Ui::new()?;
    let draw = |f: &mut Form, ui: &mut Ui| {
        ui.begin([859, 661]);
        f.draw(ui, 859, 661)
    };
    for i in 0..SECTIONS.len() {
        f.page = i;
        draw(&mut f, &mut ui)?;
    }
    f.page = 3;
    draw(&mut f, &mut ui)?;
    // Hit-test the display backend with the minimum client dimensions.
    let position = f
        .widgets
        .hits
        .iter()
        .find_map(|(r, h)| (*h == Hit::Setting(7)).then_some(*r))
        .context("missing backend field")?;
    f.click(position[0] + 1, position[1] + 1, false);
    draw(&mut f, &mut ui)?;
    let choice = f
        .widgets
        .hits
        .iter()
        .find_map(|(r, h)| (*h == Hit::Choice(if cfg!(windows) { 2 } else { 0 })).then_some(*r))
        .context("missing graphics backend choice")?;
    f.click(choice[0] + 1, choice[1] + 1, false);
    assert_eq!(
        f.options.graphics().backend,
        if cfg!(windows) {
            "DirectX 11"
        } else {
            "Vulkan 1.3"
        }
    );
    Ok(())
}

#[test]
fn game_start_requires_both_previews_and_records_paths() -> Result<()> {
    let mut f = Form::new(Options::default(), Controls::default())?;
    assert!(f.launch().is_err());
    for p in &mut f.panes {
        p.selected = Some(p.root.join("Test"));
        p.detail = Some(Default::default());
    }
    f.launch()?;
    assert!(matches!(f.action, Some(Action::Start(..))));
    for (index, section) in RECENT.iter().enumerate() {
        assert_eq!(
            f.options.recent(section).first(),
            f.panes[index].selected.as_ref()
        );
    }
    Ok(())
}

#[test]
fn keyboard_capture_updates_only_the_selected_binding() -> Result<()> {
    let mut f = Form::new(
        Options::default(),
        Controls::parse("SECURITY_S, keyboard, A, 0, 7\nSECURITY_S, keyboard, V, 0")?,
    )?;
    f.customize();
    f.edit(EditAction::Select(0), true)?;
    f.edit(EditAction::Grab, false)?;
    f.key(KeyCode::KeyZ, "z", 3);
    f.key(KeyCode::Enter, "", 0);
    assert_eq!(
        f.controls,
        Controls::parse("SECURITY_S, keyboard, Z, 3, 7\nSECURITY_S, keyboard, V, 0")?
    );
    f.edit(EditAction::Remove, false)?;
    assert_eq!(f.controls.bindings.len(), 1);
    Ok(())
}

#[test]
fn missing_default_train_clears_selection_and_disables_start() -> Result<()> {
    let mut f = Form::new(Options::default(), Controls::default())?;
    assert!(f.default_train);
    f.panes[1].selected = Some(f.panes[1].root.join("Previous"));
    f.panes[1].detail = Some(Default::default());
    f.panes[0].selected = Some(f.panes[0].root.join("Route.csv"));
    f.panes[0].detail = Some(browser::Preview {
        suggestion: "Absent train".into(),
        ..Default::default()
    });
    f.suggest();
    assert!(f.panes[1].selected.is_none());
    assert!(f.panes[1].error.contains("Absent train"));
    assert!(f.launch().is_err());
    assert!(f.options.recent(RECENT[0]).is_empty());
    Ok(())
}
