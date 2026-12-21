use super::*;

fn settle_browser(form: &mut Form, ui: &mut Ui) -> Result<()> {
    let start = std::time::Instant::now();
    loop {
        ui.begin([859, 661]);
        form.draw(ui, 859, 661)?;
        if !form.needs_poll() {
            return Ok(());
        }
        anyhow::ensure!(start.elapsed().as_secs() < 10, "pending launcher scan");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

fn click_control(form: &mut Form, id: Hit) -> Result<()> {
    let [x, y, w, h] = form
        .widgets
        .hits
        .iter()
        .find_map(|(r, h)| (*h == id).then_some(*r))
        .context("missing browser button")?;
    form.click(x + w / 2, y + h / 2, false);
    Ok(())
}

#[test]
fn navigate_outside_default_root_and_remember_independent_folders() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    let mut saved = vec![];
    for (i, label) in ["港鐵 Route", "電車 Train"].into_iter().enumerate() {
        let root = temp.path().join(label);
        let sub = root.join("Next folder");
        fs::create_dir_all(&sub)?;
        for n in 0..24 {
            fs::create_dir_all(root.join(format!("Group {n}")))?;
        }
        form.panes[i].root = root.clone();
        form.navigate(i, root.clone(), false);
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].rows[0].name, "..");
        form.focus = i;
        form.key(KeyCode::Backspace, "", 0);
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].dir, temp.path());
        click_control(&mut form, Hit::History(i))?;
        settle_browser(&mut form, &mut ui)?;
        click_control(&mut form, Hit::Choice(1))?;
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].dir, root);
        form.panes[i].offset = 7;
        click_control(&mut form, Hit::Location(i))?;
        form.ime(&format!("\"{}\"", sub.display()), true);
        form.key(KeyCode::Enter, "", 0);
        assert!(form.action.is_none());
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].dir, sub);
        form.key(KeyCode::ArrowLeft, "", 4);
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].offset, 7);
        form.key(KeyCode::KeyL, "", 2);
        form.key(KeyCode::KeyX, "missing", 0);
        form.key(KeyCode::Enter, "", 0);
        settle_browser(&mut form, &mut ui)?;
        assert!(!form.panes[i].scan_error.is_empty());
        form.key(KeyCode::Backspace, "", 0);
        settle_browser(&mut form, &mut ui)?;
        assert_eq!(form.panes[i].dir, root);
        assert!(form.panes[i].scan_error.is_empty());
        saved.push(root);
    }
    let reopened = Form::new(form.options.clone(), Controls::default())?;
    assert_eq!(reopened.panes[0].dir, saved[0]);
    assert_eq!(reopened.panes[1].dir, saved[1]);
    Ok(())
}

#[test]
fn path_editing_cancel_and_direct_selection_never_launch() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let train = temp.path().join("試驗列車 01");
    fs::create_dir_all(&train)?;
    fs::write(train.join("train.dat"), "")?;
    let route = temp.path().join("Test line.csv");
    fs::write(&route, "With Track\n0,.Curve 0\n100,.Curve 0\n")?;
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    form.key(KeyCode::KeyL, "", 2);
    form.ime("discard", true);
    form.key(KeyCode::Escape, "", 0);
    assert!(form.address.is_none() && form.action.is_none());
    form.key(KeyCode::KeyL, "", 2);
    form.ime(&route.to_string_lossy(), true);
    form.key(KeyCode::Enter, "", 0);
    form.key(KeyCode::Tab, "", 0);
    form.ime(&train.to_string_lossy(), true);
    form.ime("列", true);
    form.key(KeyCode::Backspace, "", 0);
    form.key(KeyCode::NumpadEnter, "", 0);
    settle_browser(&mut form, &mut ui)?;
    assert!(form.action.is_none() && !form.default_train);
    assert_eq!(form.panes[0].selected.as_ref(), Some(&route));
    assert_eq!(form.panes[1].selected.as_ref(), Some(&train));
    for p in &form.panes {
        assert!(p.detail.is_some(), "{}", p.error);
    }
    form.key(KeyCode::KeyL, "", 2);
    form.ime(&train.join("train.dat").to_string_lossy(), true);
    form.key(KeyCode::Enter, "", 0);
    settle_browser(&mut form, &mut ui)?;
    assert_eq!(form.panes[1].selected.as_ref(), Some(&train));
    Ok(())
}

#[cfg(windows)]
#[test]
fn drive_root_parent_and_empty_address_show_local_drives() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    let working = std::env::current_dir()?;
    let drive = working.ancestors().last().context("Windows volume")?;
    assert_eq!(browser::parent(drive), Some(PathBuf::new()));
    form.key(KeyCode::KeyL, "", 2);
    form.key(KeyCode::Delete, "", 0);
    form.key(KeyCode::Enter, "", 0);
    settle_browser(&mut form, &mut ui)?;
    assert!(
        form.panes[0]
            .rows
            .iter()
            .any(|r| r.folder && r.path == drive)
    );
    Ok(())
}

#[test]
fn scaled_display_menu_accepts_physical_clicks_and_keeps_legacy_factor() -> Result<()> {
    use crate::ui::ScaleChoice;
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    form.page = 3;
    form.options_tab = 3;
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

#[cfg(windows)]
#[test]
fn temporal_choices_keep_backend_and_clear_incompatible_modes() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let choose = |form: &mut Form, key: &str, choice| -> Result<()> {
        let index = form
            .fields
            .iter()
            .position(|field| field.key == key)
            .context("missing option")?;
        form.popup = Some(Hit::Setting(index));
        form.choose(choice)
    };
    form.hw = openbve_rhi::HardwareCapabilities::simulated("rtx5070ti_16g").context("profile")?;
    choose(&mut form, "Graphics Backend", 2)?;
    assert!(!form.capabilities().hardware_rt);
    choose(&mut form, "Graphics Backend", 0)?;
    choose(&mut form, "upscaler", 2)?;
    assert_eq!(form.options.graphics().backend, "Vulkan 1.3");
    assert!(
        form.capabilities().fsr && form.capabilities().hardware_rt && !form.capabilities().dlss
    );
    let options = crate::cli::Options::live(&form.options)?;
    assert_eq!(options.backend, Some(crate::Backend::Vulkan));
    assert!(options.temporal()?.compute_upscale());
    choose(&mut form, "Graphics Backend", 1)?;
    if cfg!(windows) {
        assert!(form.capabilities().dlss);
    }
    choose(&mut form, "Graphics Mode", 1)?;
    assert_eq!(form.options.get("quality", "Ray Tracing"), Some("Off"));
    choose(&mut form, "Graphics Mode", 3)?;
    assert_eq!(form.options.get("quality", "Ray Tracing"), Some("On"));
    choose(&mut form, "Graphics Mode", 2)?;
    assert_eq!(form.options.get("quality", "Ray Tracing"), Some("Off"));
    choose(&mut form, "upscaler", 1)?;
    choose(&mut form, "frameGeneration", 1)?;
    assert_eq!(
        form.options.get("display", "Graphics Backend"),
        Some("DirectX 12")
    );
    assert_eq!(form.options.get("quality", "upscaler"), Some("dlss4"));
    choose(&mut form, "frameGeneration", 2)?;
    assert_eq!(form.options.get("quality", "upscaler"), Some("native"));
    choose(&mut form, "denoiser", 2)?;
    assert_eq!(
        form.options.get("quality", "rayReconstruction"),
        Some("true")
    );
    assert_eq!(form.options.get("quality", "Ray Tracing"), Some("On"));
    assert_eq!(form.options.get("quality", "frameGeneration"), Some("off"));
    choose(&mut form, "Graphics Mode", 4)?;
    assert_eq!(form.options.get("quality", "Ray Tracing"), Some("Path"));
    choose(&mut form, "Graphics Mode", 2)?;
    assert_eq!(
        form.options.get("quality", "rayReconstruction"),
        Some("false")
    );
    choose(&mut form, "Graphics Backend", 0)?;
    assert_eq!(form.options.get("quality", "frameGeneration"), Some("off"));
    Ok(())
}

#[test]
fn options_pages_round_trip_each_control_and_preserve_unrelated_scalars() -> Result<()> {
    // Selecting GPU Adapter creates live DXGI and Vulkan devices. Serialize
    // those probes with the Windows instrument and desktop renderer tests.
    #[cfg(windows)]
    let _gpu = crate::GPU_TEST
        .lock()
        .map_err(|_| anyhow::anyhow!("GPU test aborted"))?;
    let mut ui = Ui::new()?;
    let temp = tempfile::tempdir()?;
    let path = temp.path().join("options.cfg");
    let mut form = Form::new(
        Options::parse(
            "[quality]\nanisotropicFilteringMaximum=8\nanisotropicFilteringLevel=12\nanisotropicFilteringLevel=8\n[display]\nforwardsCompatibleContext=true\ncustom=retained\n",
        ),
        Controls::default(),
    )?;
    assert_eq!(
        form.options.get("quality", "anisotropicFilteringLevel"),
        Some("8")
    );
    assert_eq!(
        form.options
            .as_str()
            .matches("anisotropicFiltering")
            .count(),
        1
    );
    for code in ["en-US", "zh-HK", "zh-TW", "ja-JP"] {
        form.lang = pages::language(code)?;
        for tab in 0..5 {
            form.options_preview(tab);
            ui.begin([859, 661]);
            form.draw(&mut ui, 859, 661)?;
            for &(r, _) in &form.widgets.hits {
                assert!(
                    r[0] >= 0 && r[0] + r[2] <= 859 && r[1] + r[3] <= 661,
                    "overflow {r:?}"
                );
            }
        }
    }
    for index in 0..form.fields.len() {
        let field = &form.fields[index];
        let (section, key) = (field.section, field.key);
        if section == "action" {
            continue;
        }
        for value in field.test_values() {
            form.select_setting(index, &value)?;
            form.options.save(&path)?;
            let saved = Options::read(&path)?;
            let expected = match (key, value.as_str()) {
                ("Graphics Mode", "Path Traced") => "Ray Traced",
                ("hudSize", _) => {
                    assert!(saved.get("interface", "folder").is_some());
                    continue;
                }
                ("uiscalefactor", _) => {
                    assert_eq!(saved.get(section, "uiScalePercent"), Some(value.as_str()));
                    continue;
                }
                _ => value.as_str(),
            };
            assert_eq!(saved.get(section, key), Some(expected), "{section}.{key}");
            assert_eq!(saved.get("display", "custom"), Some("retained"));
            assert_eq!(
                saved.get("display", "forwardsCompatibleContext"),
                Some("true")
            );
        }
    }
    form.options.toggle_input_plugin("Station.dll")?;
    assert_eq!(
        form.options.recent("enableInputDevicePlugins"),
        [PathBuf::from("Station.dll")]
    );
    form.options.toggle_input_plugin("Station.dll")?;
    assert!(form.options.recent("enableInputDevicePlugins").is_empty());
    Ok(())
}

#[test]
fn missing_content_on_first_launch_keeps_details_visible() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    for pane in &mut form.panes {
        pane.scan_error = "missing folder".to_owned();
        pane.loading = false;
    }
    ui.begin([859, 661]);
    form.draw(&mut ui, 859, 661)?;
    assert!(form.details.iter().all(|r| r[2] > 0 && r[3] > 0));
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
    assert!(hit(&form, Hit::Detail(0, 0)).is_ok());
    assert!(hit(&form, Hit::Detail(1, 0)).is_ok());
    assert!(hit(&form, Hit::Browser(0, 2)).is_err());
    form.panes[0].selected = Some(form.panes[0].root.join("Harbour.csv"));
    form.panes[0].detail = Some(Default::default());
    draw(&mut form, &mut ui)?;
    let settings = hit(&form, Hit::Detail(0, 4))?;
    assert!(hit(&form, Hit::Detail(1, 0)).is_ok());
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
    f.options_tab = 3;
    draw(&mut f, &mut ui)?;
    // Hit-test the display backend with the minimum client dimensions.
    let position = f
        .widgets
        .hits
        .iter()
        .find_map(|(r, h)| {
            matches!(h, Hit::Setting(i) if f.fields[*i].key=="Graphics Backend").then_some(*r)
        })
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
fn folder_path_and_info_boxes_support_character_drag_selection_and_context_menu() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    settle_browser(&mut form, &mut ui)?;
    let sample_dir = PathBuf::from(r"C:\Routes\港鐵東鐵線");
    for i in 0..2 {
        form.panes[i].dir = sample_dir.clone();
        form.panes[i].selected = Some(sample_dir.join("test"));
        form.panes[i].detail = Some(browser::Preview {
            text: "OpenBVE 港鐵屯馬綫\nSP1900 EMU".into(),
            ..Default::default()
        });
    }
    ui.begin([1000, 720]);
    form.draw(&mut ui, 1000, 720)?;

    // Copy details button is removed; right-click & mouse drag select individual characters.
    assert!(
        !form
            .widgets
            .hits
            .iter()
            .any(|(_, hit)| matches!(hit, Hit::Context(_)))
    );

    // 1. Folder path: press-and-drag directly on an unfocused path selects exact Unicode letters.
    let loc_rect = form.location_rects[0];
    let loc_y = loc_rect[1] + loc_rect[3] / 2;
    let stops = form.location_stops[0].clone();
    assert!(stops.len() > 6);
    let (start_x, start_off) = stops[stops.len() - 4];
    let (end_x, end_off) = stops[stops.len() - 1];
    form.click(start_x, loc_y, false);
    form.move_to(end_x, loc_y);
    form.release();
    let expected_path_slice = &sample_dir
        .to_string_lossy()
        .replace('/', std::path::MAIN_SEPARATOR_STR)[start_off..end_off];
    assert_eq!(
        form.address.as_ref().map(|a| a.selected_text()),
        Some(expected_path_slice)
    );
    // Right-click on the path preserves the selected characters and opens Cut/Copy/Paste/Select All.
    form.right_click(start_x, loc_y);
    assert!(form.context.is_some());
    assert_eq!(
        form.address.as_ref().map(|a| a.selected_text()),
        Some(expected_path_slice)
    );
    ui.begin([1000, 720]);
    form.draw(&mut ui, 1000, 720)?;
    assert!(
        form.widgets
            .hits
            .iter()
            .any(|(_, h)| *h == Hit::Context(text::ContextAction::Copy))
    );
    click_control(&mut form, Hit::Context(text::ContextAction::SelectAll))?;
    assert_eq!(
        form.address.as_ref().map(|a| a.selected_text()),
        Some(
            sample_dir
                .to_string_lossy()
                .replace('/', std::path::MAIN_SEPARATOR_STR)
                .as_str()
        )
    );

    // 2. Route & Train info boxes: press-and-drag selects individual characters across lines,
    //    and right-click opens Copy / Select All without clearing the selection.
    for i in 0..2 {
        ui.begin([1000, 720]);
        form.draw(&mut ui, 1000, 720)?;
        let (x0, off0) = form.info_boxes[i]
            .line_stop(0, 8)
            .context("missing first line char stop")?;
        let y0 = form.info_boxes[i].row_y(0);
        let (x1, off1) = form.info_boxes[i]
            .line_stop(1, 6)
            .context("missing second line char stop")?;
        let y1 = form.info_boxes[i].row_y(1);
        form.click(x0, y0, false);
        form.move_to(x1, y1);
        form.release();
        let source = form.info_text(i).to_owned();
        assert_eq!(
            form.info_boxes[i].selected_text(&source),
            &source[off0..off1]
        );
        assert_eq!(
            form.info_boxes[i].selected_text(&source),
            "港鐵屯馬綫\nSP1900"
        );

        form.right_click(x0, y0);
        assert!(form.context.is_some());
        assert_eq!(
            form.info_boxes[i].selected_text(&source),
            "港鐵屯馬綫\nSP1900"
        );
        ui.begin([1000, 720]);
        form.draw(&mut ui, 1000, 720)?;
        assert!(
            form.widgets
                .hits
                .iter()
                .any(|(_, h)| *h == Hit::Context(text::ContextAction::Copy))
        );
        click_control(&mut form, Hit::Context(text::ContextAction::SelectAll))?;
        assert_eq!(form.info_boxes[i].selected_text(&source), source.as_str());
    }
    Ok(())
}

#[test]
fn installation_directory_boxes_accept_typing_drag_selection_context_menu_and_picker_results()
-> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    form.options_preview(2);
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;

    let route_idx = form
        .fields
        .iter()
        .position(|f| f.key == "routeDirectory")
        .context("missing routeDirectory field")?;
    let (rect, stops, _) = form
        .folder_metrics
        .get(&route_idx)
        .cloned()
        .context("missing folder_metrics for routeDirectory")?;
    let cy = rect[1] + rect[3] / 2;
    assert!(stops.len() > 5);
    // Drag-select a substring directly on the unfocused Installation Directory box.
    let (x0, o0) = stops[stops.len() - 4];
    let (x1, o1) = stops[stops.len() - 1];
    form.click(x0, cy, false);
    form.move_to(x1, cy);
    form.release();
    let expected = form.folder_display_value(route_idx);
    assert_eq!(
        form.folder_edit.as_ref().map(|(_, e)| e.selected_text()),
        Some(&expected[o0..o1])
    );
    // Right-click opens Cut/Copy/Paste/Select All without clearing selection.
    form.right_click(x0, cy);
    assert!(form.context.is_some());
    assert_eq!(
        form.folder_edit.as_ref().map(|(_, e)| e.selected_text()),
        Some(&expected[o0..o1])
    );
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    click_control(&mut form, Hit::Context(text::ContextAction::SelectAll))?;
    // Typing / IME replaces the path and Enter commits it into Options.
    form.ime(r"D:\MyOpenBVE\Railway", true);
    form.key(KeyCode::Enter, "", 0);
    assert!(form.folder_edit.is_none());
    assert_eq!(
        form.options.get("packages", "routeDirectory"),
        Some(r"D:\MyOpenBVE\Railway")
    );
    // Non-blocking Explorer picker result updates the option cleanly.
    form.apply_dialog_result(DialogResult::OptionFolder(
        route_idx,
        Ok(Some(PathBuf::from(r"E:\Picked\Railway"))),
    ));
    assert_eq!(
        form.options.get("packages", "routeDirectory"),
        Some(r"E:\Picked\Railway")
    );
    Ok(())
}

#[test]
fn package_management_page_matches_openbve_installed_list_and_actions() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    form.page = 4;
    form.packages.db.routes.push(packages::PackageInfo {
        guid: "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee".into(),
        name: "MTR Tuen Ma Line".into(),
        version: "1.0.0".into(),
        author: "HKRSC".into(),
        website: "https://example.invalid".into(),
        description: "Test route".into(),
        kind: packages::PackageType::Route,
        ..Default::default()
    });
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    for expected in [
        Hit::Package(PkgAction::TypeCombo),
        Hit::Package(PkgAction::Row(0)),
        Hit::Package(PkgAction::StartInstall),
        Hit::Package(PkgAction::StartCreate),
        Hit::Package(PkgAction::Uninstall),
    ] {
        assert!(form.widgets.hits.iter().any(|(_, h)| *h == expected));
    }
    // Switching package type dropdown to Trains filters the grid.
    click_control(&mut form, Hit::Package(PkgAction::TypeCombo))?;
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    click_control(&mut form, Hit::Choice(1))?;
    assert_eq!(form.packages.filter, packages::PackageType::Train);
    assert!(form.packages.current_list().is_empty());
    // Install and Create views open cleanly and Cancel returns to List.
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    click_control(&mut form, Hit::Package(PkgAction::StartInstall))?;
    assert_eq!(form.packages.view, PkgView::Install);
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    click_control(&mut form, Hit::Package(PkgAction::Cancel))?;
    assert_eq!(form.packages.view, PkgView::List);
    ui.begin([920, 700]);
    form.draw(&mut ui, 920, 700)?;
    click_control(&mut form, Hit::Package(PkgAction::StartCreate))?;
    assert_eq!(form.packages.view, PkgView::Create);
    Ok(())
}

#[test]
fn clicking_route_or_train_image_opens_native_popup_without_hiding_description() -> Result<()> {
    let mut form = Form::new(Options::default(), Controls::default())?;
    let mut ui = Ui::new()?;
    settle_browser(&mut form, &mut ui)?;
    let img = Arc::new(image::RgbaImage::from_pixel(
        640,
        360,
        image::Rgba([40, 120, 210, 255]),
    ));
    for i in 0..2 {
        form.panes[i].selected = Some(form.panes[i].dir.join("sample"));
        form.panes[i].detail = Some(browser::Preview {
            text: format!("Description {i}"),
            image: Some(img.clone()),
            ..Default::default()
        });
    }
    ui.begin([1000, 720]);
    form.draw(&mut ui, 1000, 720)?;

    for i in 0..2 {
        click_control(&mut form, Hit::ImagePreview(i))?;
        assert!(form.image_popup_focus);
        let popup = form.image_popup.as_ref().context("missing image popup")?;
        assert_eq!(popup.image.dimensions(), (640, 360));
        assert_eq!(form.panes[i].detail_tab, 0);
        // Description remains visible alongside the thumbnail after clicking the image.
        ui.begin([1000, 720]);
        form.draw(&mut ui, 1000, 720)?;
        assert!(form.widgets.hits.iter().any(|(_, h)| *h == Hit::Info(i)));
    }
    // Verify gradient + centered aspect-preserving draw at both wide and tall extents.
    for [w, h] in [[960u32, 600], [400, 700]] {
        ui.begin([w, h]);
        draw_image_popup(&mut ui, &img, w as i32, h as i32);
    }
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

#[test]
fn reverse_spawn_parity() -> Result<()> {
    let mut dat = crate::demo_train()?;
    let mut consist = dat.consist()?;
    let mut car = consist.cars[0].clone();
    car.body.axles = [-6., 8.];
    car.front_bogie.axles = [-1., 2.];
    car.length = 22.;
    consist.cars[0].coupler.distances = [0.12, 0.25];
    consist.cars.push(car);
    let last = consist.cars.len() - 1;
    let old = dat.cab.car.0;
    consist.reverse(&mut dat);
    assert_eq!(dat.cab.car.0, old);
    assert_eq!(consist.cars[0].length, 22.);
    assert_eq!(consist.cars[0].body.axles, [-8., 6.]);
    assert_eq!(consist.cars[0].rear_bogie.axles, [-2., 1.]);
    assert!(consist.cars[0].body.reversed);
    assert_eq!(consist.cars[last - 1].coupler.distances, [0.12, 0.25]);
    consist.reverse(&mut dat);
    assert_eq!(dat.cab.car.0, old);
    assert!(!consist.cars[last].body.reversed);
    Ok(())
}

#[test]
fn pause_options_gate_real_hit_targets_and_hold_edits_until_apply() -> Result<()> {
    let mut ui = Ui::new()?;
    let mut f = Form::in_game(
        Options::parse("[display]\nGraphics Backend = DirectX 12\n[train]\nReverse Consist = true"),
        Controls::default(),
    )?;
    let field = |key: &str| {
        f.fields
            .iter()
            .position(|s| s.key == key)
            .context("test field")
    };
    let fixed = [field("Graphics Backend")?, field("GPU Adapter")?];
    let pipeline = field("Graphics Mode")?;
    let rt = field("rtSun")?;
    let dlss = field("dlssPreset")?;
    let fg = field("multiplier")?;
    let draw = |f: &mut Form, ui: &mut Ui| -> Result<()> {
        ui.begin([859, 661]);
        f.draw(ui, 859, 661)
    };
    for name in openbve_rhi::hardware::PROFILES {
        f.hw = openbve_rhi::HardwareCapabilities::simulated(name).context("profile")?;
        draw(&mut f, &mut ui)?;
        click_control(&mut f, Hit::AutoDetect)?;
        draw(&mut f, &mut ui)?;
        assert_eq!(
            f.options.get("quality", "preset"),
            Some(crate::hardware::PRESETS[crate::hardware::auto(f.hw)])
        );
        let visible = |f: &Form, hit| f.widgets.hits.iter().any(|(_, h)| *h == hit);
        for i in fixed {
            assert!(!visible(&f, Hit::Setting(i)));
        }
        assert!(!f.reverse_consist);
        assert!(!f.fields.iter().any(|v| v.key == "Reverse Consist"));
        assert_eq!(
            visible(&f, Hit::Preset(4)),
            crate::hardware::overdrive(f.hw)
        );
        assert_eq!(visible(&f, Hit::Setting(rt)), f.hw.hardware_rt);
        assert_eq!(visible(&f, Hit::Setting(dlss)), f.hw.dlss);
        click_control(&mut f, Hit::Setting(fg))?;
        draw(&mut f, &mut ui)?;
        assert_eq!(visible(&f, Hit::Choice(2)), f.hw.mfg);
        f.key(KeyCode::Escape, "", 0);
        draw(&mut f, &mut ui)?;
        click_control(&mut f, Hit::Setting(pipeline))?;
        draw(&mut f, &mut ui)?;
        assert_eq!(visible(&f, Hit::Choice(3)), f.hw.hardware_rt);
        assert_eq!(visible(&f, Hit::Choice(4)), f.hw.hardware_rt);
        click_control(&mut f, Hit::Choice(1))?;
        assert_eq!(f.options.get("quality", "preset"), Some("Custom"));
        assert_eq!(f.options.get("quality", "Graphics Mode"), Some("Classic"));
        assert!(!f.apply && f.action.is_none());
    }
    draw(&mut f, &mut ui)?;
    click_control(&mut f, Hit::Apply)?;
    assert!(f.apply);
    Ok(())
}

/// Run separately in a portable test directory with a real route and DX11 options.
#[cfg(windows)]
#[test]
fn dx11_form_to_driving() -> Result<()> {
    use winit::platform::windows::EventLoopBuilderExtWindows;
    let Some(path) = std::env::var_os("MBVE_DX11_ROUTE") else {
        return Ok(());
    };
    let train = std::env::var_os("MBVE_DX11_TRAIN").context("train")?;
    let cfg = crate::ui::options()?;
    let mut form = Form::new(cfg.clone(), Controls::default())?;
    form.preview(Path::new(&path), Path::new(&train), false)?;
    let mut ui = Ui::new()?;
    ui.begin([1100, 800]);
    form.draw(&mut ui, 1100, 800)?;
    click_control(&mut form, Hit::Start)?;
    let Some(Action::Start(route, train, false)) = form.action else {
        anyhow::bail!("Start Game unavailable")
    };
    let mut opts = crate::cli::Options::parse(vec!["--no-plugins".into()])?;
    opts.route = Some(route);
    opts.train = Some(train);
    opts.apply_preferences(&cfg)?;
    assert_eq!(opts.backend, Some(crate::Backend::Dx11));
    assert!(!opts.temporal()?.enabled());
    opts.explicit_start = true;
    opts.start_position = std::env::var("MBVE_DX11_START")?.parse()?;
    opts.profile_log = Some(std::env::current_exe()?.with_extension("csv"));
    opts.profile_run = Some((opts.start_position + 10., 72.));
    opts.capture_size = Some([1280, 720]);
    let mut events = crate::Events {
        window: Some(
            winit::event_loop::EventLoop::builder()
                .with_any_thread(true)
                .build()?,
        ),
        ..Default::default()
    };
    assert!(matches!(
        crate::launch(opts, &cfg, &mut events, false)?,
        crate::Next::Exit
    ));
    Ok(())
}

#[test]
fn optional_signals_are_local_to_a_route() -> Result<()> {
    let mut form = Form::new(
        Options::parse("[route]\nDefault Signals = Japanese"),
        Controls::default(),
    )?;
    let a = Path::new("old route=1.csv");
    let b = Path::new("old route=2.csv");
    assert_eq!(form.options.signals_for(a), None);
    form.panes[0].selected = Some(a.into());
    form.popup = Some(Hit::Signals);
    form.choose(
        1 + crate::ui::signal_sets()
            .iter()
            .position(|p| p.0 == "KCR")
            .context("KCR assets")?,
    )?;
    let cfg = Options::parse(form.options.as_str());
    assert_eq!(cfg.signals_for(a), Some("KCR"));
    assert_eq!(cfg.signals_for(b), None);
    form.options.set_signals(b, "KCR")?;
    form.popup = Some(Hit::Signals);
    form.choose(0)?;
    assert_eq!(form.options.signals_for(a), None);
    assert_eq!(form.options.signals_for(b), Some("KCR"));
    Ok(())
}

#[test]
fn options_page4_cache_controls_localize_and_clear_cache_root() -> Result<()> {
    let _guard = crate::CACHE_TEST
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    struct RestoreCache(openbve_rhi::cache::CacheConfig);
    impl Drop for RestoreCache {
        fn drop(&mut self) {
            openbve_rhi::cache::configure(self.0.clone());
            crate::sync_derived_cache();
        }
    }
    let _restore = RestoreCache(openbve_rhi::cache::config());
    let temp = tempfile::tempdir()?;
    let cache_root = temp.path().join("cache");
    let content_file = temp.path().join("LegacyContent_readonly.b3d");
    fs::write(&content_file, b"CreateMeshBuilder\n")?;
    let content_mtime = fs::metadata(&content_file)?.modified()?;

    openbve_rhi::cache::write_atomic(&cache_root.join("shaders").join("s.bin"), &[1u8; 2048])?;
    openbve_rhi::cache::write_atomic(&cache_root.join("pso").join("p.pso"), &[2u8; 4096])?;
    openbve_rhi::cache::write_atomic(
        &cache_root
            .join("derived")
            .join("geom")
            .join("ab")
            .join("g.mbvedrv"),
        &[3u8; 8192],
    )?;
    openbve_rhi::cache::configure(openbve_rhi::cache::CacheConfig {
        root: Some(cache_root.clone()),
        enabled: true,
        max_mib: 4096,
        ..Default::default()
    });
    // Keep the global derived store detached during this UI test so parallel asset tests
    // cannot write extra files into this isolated temporary cache directory.
    openbve_formats::derived_cache::configure_global(None);

    let mut form = Form::new(
        Options::parse("[quality]\npreset = Ultra\n[cache]\nenabled = true\nmaxMib = 4096\n"),
        Controls::default(),
    )?;
    let mut ui = Ui::new()?;
    for code in ["en-US", "zh-HK", "zh-TW", "ja-JP"] {
        form.lang = pages::language(code)?;
        form.options_preview(3);
        ui.begin([859, 661]);
        form.draw(&mut ui, 859, 661)?;
        for &(r, _) in &form.widgets.hits {
            assert!(
                r[0] >= 0 && r[0] + r[2] <= 859 && r[1] + r[3] <= 661,
                "{code} overflow {r:?}"
            );
        }
    }

    let enabled_idx = form
        .fields
        .iter()
        .position(|f| f.section == "cache" && f.key == "enabled")
        .context("missing cache.enabled")?;
    let max_idx = form
        .fields
        .iter()
        .position(|f| f.section == "cache" && f.key == "maxMib")
        .context("missing cache.maxMib")?;
    let clear_idx = form
        .fields
        .iter()
        .position(|f| f.section == "action" && f.key == "clearCache")
        .context("missing action.clearCache")?;

    // Toggling cache settings preserves the active graphics preset.
    form.select_setting(enabled_idx, "false")?;
    form.select_setting(max_idx, "2048")?;
    assert_eq!(form.options.get("quality", "preset"), Some("Ultra"));
    assert_eq!(form.options.get("cache", "enabled"), Some("false"));
    assert_eq!(form.options.get("cache", "maxMib"), Some("2048"));

    // Live readout reflects disk usage and Clear Cache removes only cache subdirectories.
    assert_eq!(
        openbve_rhi::cache::disk_usage_at(&cache_root).total_bytes(),
        2048 + 4096 + 8192
    );
    click_control(&mut form, Hit::Setting(clear_idx))?;
    assert_eq!(
        openbve_rhi::cache::disk_usage_at(&cache_root).total_bytes(),
        0
    );
    assert_eq!(fs::read(&content_file)?, b"CreateMeshBuilder\n");
    assert_eq!(fs::metadata(&content_file)?.modified()?, content_mtime);
    Ok(())
}

#[cfg(windows)]
#[test]
fn reversed_start_uses_checked_train_page_and_front_cab() -> Result<()> {
    let Some(route) = std::env::var_os("MBVE_REVERSE_ROUTE") else {
        return Ok(());
    };
    let train = std::env::var_os("MBVE_REVERSE_TRAIN").context("train")?;
    let cfg = crate::ui::options()?;
    let mut form = Form::new(cfg.clone(), Controls::default())?;
    form.preview_settings("start-settings", Path::new(&route), Path::new(&train))?;
    assert!(!form.reverse_consist);
    let mut ui = Ui::new()?;
    ui.begin([1100, 800]);
    form.draw(&mut ui, 1100, 800)?;
    click_control(&mut form, Hit::Reverse)?;
    click_control(&mut form, Hit::Start)?;
    let Some(Action::Start(route, train, true)) = form.action else {
        anyhow::bail!("reversal missing")
    };
    let mut opts = crate::cli::Options::parse(vec!["--no-plugins".into()])?;
    opts.route = Some(route);
    opts.train = Some(train);
    opts.reverse_consist = true;
    opts.frames = Some(2);
    opts.explicit_start = true;
    opts.start_position = 4543.;
    opts.dump_frame = Some(std::env::current_exe()?.with_extension("png"));
    opts.capture_size = Some([2560, 1440]);
    opts.apply_preferences(&cfg)?;
    assert!(matches!(
        crate::launch(opts, &cfg, &mut crate::Events::default(), false)?,
        crate::Next::Exit
    ));
    Ok(())
}
