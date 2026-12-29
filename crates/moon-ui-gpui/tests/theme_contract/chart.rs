//! Static contracts for the platform-specific chart shaders.

use std::path::Path;

use super::support::*;

/// Every cancel, forced cancel and price move sends the `OrderTarget` captured with the row the
/// user acted on, from the click down to MoonProto.
///
/// Mutation: pass `uid.into()` at any of these calls. A bare uid follows the order into its next
/// phase, so a cancel clicked on a buy that fills before the send takes down its take.
#[test]
fn order_actions_send_the_captured_leg_and_never_a_bare_uid() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in ["moon-core", "moon-app", "moon-tg", "moon-ui-gpui"] {
        rust_sources(&crates.join(name).join("src"), &mut files);
    }
    let sources: Vec<_> = files
        .iter()
        .filter(|path| !path.components().any(|part| part.as_os_str() == "tests"))
        .filter(|path| path.file_name().is_some_and(|name| name != "tests.rs"))
        .map(|path| (path, code_only(&fs::read_to_string(path).expect("source"))))
        .collect();
    for call in [
        ".cancel_order(",
        ".force_cancel_order(",
        ".move_order(",
        ".orders().cancel(",
        ".orders().force_cancel(",
    ] {
        let mut found = 0;
        for (path, text) in &sources {
            for (at, _) in text.match_indices(call) {
                found += 1;
                let rest = &text[at..];
                let args = &rest[..rest.find([';', '{']).unwrap_or(rest.len())];
                assert!(
                    !args.contains("uid") && !args.contains("into("),
                    "{}: `{args}` must send the captured target",
                    path.display()
                );
            }
        }
        assert!(found > 0, "no `{call}` left to check");
    }
}

/// Exchange books leaves out the venues that `chart_tabs/books.rs` publishes. A tab, visibility or
/// book toggle missing from that chain repeats a book or hides one nobody draws.
#[test]
fn published_chart_books_follow_the_visible_tab_and_the_book_toggle() {
    let books = code_only(&read_src("chart_tabs/books.rs"));
    let collect = braced_body(&books, "fn drawn_books(");
    for part in [
        "!self.host_visible",
        "self.active_stack()",
        ".shown_panels()",
    ] {
        assert!(collect.contains(part), "drawn_books must consult {part}");
    }
    assert_eq!(collect.matches(".drawn_book()").count(), 2);
    let sync = braced_body(&books, "fn sync_chart_books(");
    assert!(
        sync.contains("let books = self.drawn_books(cx)")
            && sync.contains("b.publish_host_books(&self.group, &self.host, books)")
    );
    let backend = code_only(&read_backend());
    let publish = braced_body(&backend, "fn publish_host_books(");
    assert!(
        in_order(
            publish,
            &[
                "self.preset_charts.get_mut(group)",
                "hosts.by_name.get_mut(host)",
                "state.books = books",
                "let merged = hosts.merged(true)",
                "self.set_chart_books(group, merged)",
            ]
        ),
        "a strip must replace only its own books before publishing the group union"
    );

    let geom = code_only(&read_src("panels/chart/geom.rs"));
    let drawn = braced_body(&geom, "fn drawn_book(");
    assert!(drawn.contains("!self.historical && self.orderbook_drawn()"));

    let tabs = code_only(&read_unsplit("chart_tabs/mod.rs"));
    let merged = braced_body(&tabs, "fn merged(");
    assert!(merged.contains("self.live()") && merged.contains("if books { &s.books }"));
    for (caller, next) in [
        ("fn set_active(", "self.sync_main_chart_target(cx)"),
        (
            "fn initialize_main_chart_target(",
            "self.publish_host(true, cx)",
        ),
        ("fn sync_main_chart_target(", "self.publish_host(false, cx)"),
        ("fn publish_host(", "self.sync_chart_books(cx)"),
    ] {
        assert!(
            braced_body(&tabs, caller).contains(next),
            "{caller} must republish the drawn books via {next}"
        );
    }
}

/// A missing candle interval must not become a filled volume trapezoid on any backend.
#[test]
fn volume_hills_never_bridge_missing_candle_intervals() {
    for path in [
        "chartdx/shaders/candles.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_candles.wgsl",
    ] {
        let source = code_only(&read_src(path));
        let body = braced_body(&source, "volume_bars_vertex(");
        let guard = body
            .find("cd1.t_open > cd.t_open + tf_rel * 1.001")
            .expect("missing volume gap guard");
        let interpolation = body
            .find("float x =")
            .or_else(|| body.find("let x ="))
            .expect("hill interpolation");
        assert!(
            guard < interpolation,
            "{path}: gap rejection must precede hill interpolation"
        );
        let guard_body = braced_body(&body[guard..], "cd1.t_open");
        assert!(
            guard_body.contains("return"),
            "{path}: a detected gap must suppress the trapezoid"
        );
    }
}

/// `trade_history_hover.rs:profit_text` — dropping the `record.quote` half of the guard would
/// print a profit amount with no resolved ticker, which is exactly the unlabeled figure this
/// design refuses to show. `moon-ui-gpui` has no `[lib]`, so this invariant can only be read as
/// text.
#[test]
fn trade_hover_profit_text_never_prints_an_amount_outside_a_resolved_quote() {
    let source = code_only(&read_src("panels/chart/trade_history_hover.rs"));
    let body = braced_body(&source, "fn profit_text(");
    assert!(
        body.contains("if let Some(profit) = record.profit")
            && body.contains("&& let Some(quote) = record.quote"),
        "profit_text must gate the profit amount on a resolved quote currency, or it prints an \
         amount with no ticker"
    );
}

/// `panels/chart/trade.rs:ChartPanel::evaluate_cancel_hold` must reject a repeat before target
/// lookup when its armed window does not own the hovered chart; deleting that gate lets holding
/// Tab in one window cancel an entry in another.
#[test]
fn repeated_cancel_requires_the_armed_window_to_own_the_hovered_chart() {
    let source = code_only(&read_src("panels/chart/trade.rs"));
    let body = braced_body(&source, "fn evaluate_cancel_hold(");
    let repeat_condition = body
        .find("press == PressKind::Repeat")
        .expect("evaluate_cancel_hold must distinguish repeats");
    let ownership_condition = body
        .find("!self.backend.read(cx).cancel_hold_owns_hovered_chart(cx)")
        .expect("a repeat must reject a hovered chart owned by another window");
    let target_lookup = body
        .find("let target = self")
        .expect("evaluate_cancel_hold must look up the hovered target after its guards");
    let ownership_gate = &body[repeat_condition..target_lookup];

    assert!(
        repeat_condition < ownership_condition,
        "the repeat condition must govern the hovered-chart ownership check"
    );
    assert!(
        ownership_gate.contains("return false;"),
        "an unowned hovered chart must return before any target lookup"
    );
}

/// All three shader copies of closed-trade-history geometry must bound the arrow branch
/// (`3.5 < shape < 5.5`) strictly BEFORE the open-ended warning-badge branch (`shape > 2.5`).
///
/// Nothing in the repository compiles a shader, so a tweak landing in one backend and forgotten
/// in the others is invisible until someone runs that platform — and this workspace only runs
/// the DX11 (HLSL) backend daily. A later shape id would silently render as the warning badge on
/// whichever backend drifted.
#[test]
fn every_backend_bounds_the_arrow_branch_before_the_open_ended_warning_branch() {
    const BACKENDS: &[(&str, &str, &str)] = &[
        (
            "chartdx/shaders/order_lines.hlsl",
            "if (i.shape > 3.5 && i.shape < 5.5) {",
            "if (i.shape > 2.5) {",
        ),
        (
            "chartdx/shaders/native_marker.wgsl",
            "if in.shape > 3.5 && in.shape < 5.5 {",
            "if in.shape > 2.5 {",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "if (in.shape > 3.5 && in.shape < 5.5) {",
            "if (in.shape > 2.5) {",
        ),
    ];
    for (path, arrow_branch, warning_branch) in BACKENDS {
        let source = code_only(&read_src(path));
        let arrow_at = source
            .find(arrow_branch)
            .unwrap_or_else(|| panic!("{path}: missing the bounded arrow branch"));
        let warning_at = source
            .find(warning_branch)
            .unwrap_or_else(|| panic!("{path}: missing the open-ended warning branch"));
        assert!(
            arrow_at < warning_at,
            "{path}: the arrow branch must be tested before the open-ended warning branch"
        );
    }
}

/// `chartdx` price and volume shader contracts — removing one backend uniform, changing the
/// `VolumeStyle` layout, moving the volume draw after the 18-vertex candle draw, or restoring a
/// liquidation volume bar makes one platform silently render different chart pixels.
#[test]
fn chart_appearance_contracts_stay_identical_across_shader_backends() {
    const PRICE_BACKENDS: &[(&str, &[&str])] = &[
        (
            "chartdx/shaders/crosses.hlsl",
            &[
                "cbuffer PriceStyle",
                "return ps_last",
                "return ps_mark",
                "max(ps_m.x, 0.25)",
            ],
        ),
        (
            "chartdx/shaders/native_price.wgsl",
            &[
                "struct PriceStyle",
                "return ps.last",
                "return ps.mark",
                "max(ps.m.x, 0.25)",
            ],
        ),
        (
            "chartdx/shaders/chart_native.metal",
            &[
                "struct PriceStyle",
                "return ps.last",
                "return ps.mark",
                "max(ps.m.x, 0.25)",
            ],
        ),
    ];
    for (path, required) in PRICE_BACKENDS {
        let source = code_only(&read_src(path));
        for token in *required {
            assert!(
                source.contains(token),
                "{path}: price lines must use `{token}` from PriceStyle"
            );
        }
        let vertex = braced_body(&source, "price_line_vertex");
        for retired in ["0.82", "0.60", "0.36", "0.42", "0.72", "0.78", "* 0.85"] {
            assert!(
                !vertex.contains(retired),
                "{path}: retired hard-coded price appearance `{retired}` bypasses PriceStyle"
            );
        }
    }

    const VOLUME_BACKENDS: &[(&str, &[&str], &[&str])] = &[
        (
            "chartdx/shaders/candles.hlsl",
            &[
                "float4 vs_up;",
                "float4 vs_down;",
                "float4 vs_scale;",
                "float4 vs_m;",
                "float4 vs_m2;",
                "float4 vs_m3;",
            ],
            &[
                "vs_m.x < 0.5",
                "candles[iid + 1]",
                "vs_m3.z / max(tf_rel, 1.0)",
                "cv_bounds.w * vs_m.y",
                "cv_bounds.y + cv_bounds.w - 1.0",
                "clamp(pxh.x, cv_bounds.x, cv_bounds.x + cv_bounds.z)",
            ],
        ),
        (
            "chartdx/shaders/native_candles.wgsl",
            &[
                "up: vec4<f32>,",
                "down: vec4<f32>,",
                "scale: vec4<f32>,",
                "m: vec4<f32>,",
                "m2: vec4<f32>,",
                "m3: vec4<f32>,",
            ],
            &[
                "vs.m.x < 0.5",
                "candles[iid + 1u]",
                "vs.m3.z / max(tf_rel, 1.0)",
                "cv.bounds.w * vs.m.y",
                "cv.bounds.y + cv.bounds.w - 1.0",
                "clamp(pxh.x, cv.bounds.x, cv.bounds.x + cv.bounds.z)",
            ],
        ),
        (
            "chartdx/shaders/chart_native.metal",
            &[
                "float4 up;",
                "float4 down;",
                "float4 scale;",
                "float4 m;",
                "float4 m2;",
                "float4 m3;",
            ],
            &[
                "vs.m.x < 0.5",
                "candles[iid + 1]",
                "vs.m3.z / max(tf_rel, 1.0)",
                "cv.bounds.w * vs.m.y",
                "cv.bounds.y + cv.bounds.w - 1.0",
                "clamp(pxh.x, cv.bounds.x, cv.bounds.x + cv.bounds.z)",
            ],
        ),
    ];
    for (path, layout, geometry) in VOLUME_BACKENDS {
        let source = code_only(&read_src(path));
        let volume_style = braced_body(&source, "VolumeStyle");
        let mut last = 0;
        for member in *layout {
            let at = volume_style
                .find(member)
                .unwrap_or_else(|| panic!("{path}: VolumeStyle is missing `{member}`"));
            assert!(
                at >= last,
                "{path}: VolumeStyle member `{member}` is out of wire-layout order"
            );
            last = at;
        }
        for token in *geometry {
            assert!(
                source.contains(token),
                "{path}: volume geometry must retain `{token}`"
            );
        }
    }

    const DRAWS: &[(&str, &str, &str)] = &[
        (
            "chartdx/candles.rs",
            "context.DrawInstanced(6, bars, 0, 0);",
            "context.DrawInstanced(18, slice.candles, 0, 0);",
        ),
        (
            "chartdx/wgpu_backend/render.rs",
            "&pipelines.volume_bars",
            "&pipelines.candles",
        ),
        (
            "chartdx/metal_backend.rs",
            "&pipelines.volume_bars",
            "&pipelines.candles",
        ),
    ];
    for (path, volume_draw, candle_draw) in DRAWS {
        let source = code_only(&read_src(path));
        let volume_at = source
            .find(volume_draw)
            .unwrap_or_else(|| panic!("{path}: missing volume draw"));
        let candle_at = source
            .find(candle_draw)
            .unwrap_or_else(|| panic!("{path}: missing 18-vertex candle draw"));
        assert!(
            volume_at < candle_at,
            "{path}: volume band must draw before the 18-vertex candles"
        );
    }

    const TRADE_VOLUME_BACKENDS: &[(&str, &str)] = &[
        ("chartdx/shaders/crosses.hlsl", "c.side >= 2u"),
        ("chartdx/shaders/native_crosses.wgsl", "c.side >= 2u"),
        ("chartdx/shaders/chart_native.metal", "c.side >= 2"),
    ];
    for (path, liquidation_cull) in TRADE_VOLUME_BACKENDS {
        let source = code_only(&read_src(path));
        let volume = braced_body(&source, "volume_vertex");
        assert!(
            volume.contains(liquidation_cull),
            "{path}: per-trade volume must cull liquidations"
        );
    }
}

/// `chartdx` `vol_band_h` — wrapping the pane-height * fraction product in
/// `min(..., cap_px)` again (or in only one backend) makes the height slider inert
/// on any pane taller than a few hundred pixels, and leaves Windows and macOS
/// drawing different band heights. Nothing in this repo compiles a shader, so only
/// this text contract can catch it.
///
/// `braced_body` returns comments too, and the new comments name the removed cap, so
/// a naive substring on "cap" or `vs_m2.x` would pass with the code deleted. Comments
/// are stripped first; the return is matched as a statement a comment cannot contain.
#[test]
fn every_backend_sizes_the_candle_volume_band_from_the_pane_fraction_only() {
    const BACKENDS: &[(&str, &str, &str)] = &[
        (
            "chartdx/shaders/candles.hlsl",
            "float vol_band_h()",
            "return cv_bounds.w * vs_m.y;",
        ),
        (
            "chartdx/shaders/native_candles.wgsl",
            "fn vol_band_h()",
            "return cv.bounds.w * vs.m.y;",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "float vol_band_h(",
            "return cv.bounds.w * vs.m.y;",
        ),
    ];
    for (path, signature, expected_return) in BACKENDS {
        let body = code_only(braced_body(&read_src(path), signature));
        assert!(
            body.contains(expected_return),
            "{path}: vol_band_h must return pane height times the height fraction, with no pixel ceiling"
        );
        assert!(
            !body.contains("min("),
            "{path}: vol_band_h must not reintroduce a fixed pixel ceiling"
        );
    }
}

/// Moving the visibility guard below `aligned_ticks_ms` makes every hidden time axis resolve,
/// sort, and discard a complete selected-zone DST grid on each chart text preparation.
#[test]
fn a_hidden_time_axis_skips_tick_generation() {
    let source = code_only(&read_src("chartdx/text/prepare.rs"));
    let prepare = braced_body(&source, "pub(crate) fn prepare_text(");
    let guard = prepare
        .find("if !time_axis_visible {\n                continue;\n            }")
        .expect("hidden time axes must leave the pane before tick generation");
    let generation = prepare
        .find("crate::chartdx::axes::aligned_ticks_ms(")
        .expect("visible time axes must generate selected-zone ticks");

    assert!(
        guard < generation,
        "the visibility guard must run before selected-zone tick generation"
    );
}

/// A plausible regression is changing any grid fragment back to its interpolated vertex `px`
/// varying, which makes horizontal lines stop at the quad's diagonal seam. Removing the explicit
/// half-pixel snap is another regression: a division exactly between pixel centers can disappear
/// under the strict half-pixel test. Both edits must fail this assertion before users see broken
/// or missing price-grid lines.
#[test]
fn grid_fragments_use_raster_positions_with_one_pixel_snapping() {
    const SHADERS: &[(&str, &str, &str)] = &[
        (
            "chartdx/shaders/grid.hlsl",
            "float2 fragment_px = i.pos.xy;",
            "i.px",
        ),
        (
            "chartdx/shaders/native_grid.wgsl",
            "let fragment_px = in.pos.xy;",
            "in.px",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "float2 fragment_px = in.position.xy;",
            "in.px",
        ),
    ];

    for (path, raster_position, interpolated_position) in SHADERS {
        let source = read_src(path);
        let grid = source
            .split_once("struct GridOut")
            .unwrap_or_else(|| panic!("{path}: expected GridOut"))
            .1
            .split_once("struct CursorOut")
            .map_or_else(|| source.as_str(), |(grid, _)| grid);

        assert!(
            grid.contains(raster_position),
            "{path}: grid fragments must derive coordinates from rasterizer-generated position"
        );
        assert!(
            !grid.contains(interpolated_position),
            "{path}: interpolated grid coordinates recreate the diagonal quad seam"
        );
        assert!(
            grid.contains("floor(line_x) + 0.5") && grid.contains("floor(line_y) + 0.5"),
            "{path}: grid divisions must snap to one pixel center before the half-pixel test"
        );
        assert!(
            grid.contains("abs(fragment_px.x - snapped_x) < GRID_LINE_HALF_PX")
                && grid.contains("abs(fragment_px.y - snapped_y) < GRID_LINE_HALF_PX"),
            "{path}: grid hit tests must use the snapped one-pixel centers"
        );
    }
}

/// The zone layer — order zones and figure fills — must be drawn AFTER the grid and BEFORE the
/// candles in every backend's base pass.
///
/// The grid fragment paints the plot's background across its whole rect (`alpha = g_bg_alpha`, 1
/// unless a photo backdrop supplies the background instead — and that mode is off by default), so
/// it erases whatever was drawn between the background layer and itself. Zones sat there, and were
/// invisible on screen in the shipped configuration: nothing else catches this — the geometry is
/// built, uploaded and drawn, and every unit test, every review and a green build all pass while
/// the pixels are overwritten a microsecond later. Moving the draw back above the grid must fail
/// here.
#[test]
fn the_zone_layer_is_drawn_after_the_grid_that_would_paint_over_it() {
    const PASSES: &[(&str, &str, &str, &str, &str)] = &[
        (
            "chartdx/backend.rs",
            "pub fn render_base_d3d(",
            "self.grid.render(",
            "self.userdata.render_zones(",
            "self.candles.render(",
        ),
        (
            "chartdx/wgpu_backend/render.rs",
            "fn draw_base_layers(",
            "&pipelines.grid",
            "&pipelines.zone",
            "&pipelines.candles",
        ),
        (
            "chartdx/metal_backend.rs",
            "fn draw_base_layers(",
            "&pipelines.grid",
            "&pipelines.zone",
            "&pipelines.candles",
        ),
    ];

    for (path, signature, grid_draw, zone_draw, candle_draw) in PASSES {
        let source = read_src(path);
        // Comments are stripped first: these very call sites are documented with the reason for
        // the order, and a marker quoted in prose would move the boundary this test measures.
        let body = code_only(braced_body(&source, signature));
        let grid_at = body
            .find(grid_draw)
            .unwrap_or_else(|| panic!("{path}: expected `{grid_draw}` in the base pass"));
        assert!(
            body.contains(zone_draw),
            "{path}: expected `{zone_draw}` in the base pass"
        );
        // Tested as "NO zone draw before the grid", not "the first one is after it": a second draw
        // added above the grid is exactly the regression, and comparing first hits would miss it.
        assert!(
            !body[..grid_at].contains(zone_draw),
            "{path}: the grid paints the plot background over its whole rect, so a zone drawn \
             before it never reaches the screen"
        );
        // The other end of the sandwich: a band tints the plot, it does not bury the price action,
        // and "after the grid" alone would be satisfied by drawing it over the candles.
        let candles_at = body
            .find(candle_draw)
            .unwrap_or_else(|| panic!("{path}: expected `{candle_draw}` in the base pass"));
        assert!(
            !body[candles_at..].contains(zone_draw),
            "{path}: a zone drawn after the candles covers the price action it should sit under"
        );
        // Both halves above are measured against markers, so the order of the markers themselves
        // has to be pinned too: candles → zone → grid satisfies each half on its own.
        assert!(
            grid_at < candles_at,
            "{path}: the grid must be drawn before the candles for the sandwich to mean anything"
        );
    }
}

/// Both figure-settings frames float over the chart, so BOTH must swallow the input the chart would
/// otherwise act on — a wheel zooms, a left-press can move an order, a right-press opens the chart's
/// own menu. The guards therefore live in the one frame builder every host goes through.
///
/// The regression this exists for actually happened: the toolbar frame was written without them on
/// the belief that the tab strip does not overlap the plot, and a click on a colour swatch reached
/// the chart underneath. Adding a second frame that builds its own container, or dropping a guard
/// from `shell`, must fail here.
#[test]
fn every_figure_settings_frame_swallows_the_charts_input() {
    let src = read_src("figstyle/mod.rs");
    let shell = code_only(braced_body(
        &src,
        "fn shell<V: 'static>(id: &'static str, cx: &mut Context<V>) -> Stateful<Div>",
    ));
    for guard in [
        "on_mouse_down(MouseButton::Left",
        "on_mouse_down(MouseButton::Right",
        "on_mouse_up(MouseButton::Left",
        "on_mouse_up(MouseButton::Right",
        "on_mouse_move(",
        "on_scroll_wheel(",
    ] {
        assert!(
            shell.contains(guard),
            "the settings frame no longer stops {guard} before the chart sees it"
        );
    }
    assert_eq!(
        shell.matches("stop_propagation").count(),
        6,
        "every guard in the settings frame must stop propagation"
    );
    // One frame builder, so no host can grow a container that forgets the guards above.
    let code = code_only(&src);
    assert_eq!(
        code.matches(".absolute()").count(),
        1,
        "a figure-settings frame is built outside `shell`"
    );
}

/// All three backends draw the same five line styles.
///
/// A pattern lives in a shader, so a style added on one platform and forgotten on another is
/// invisible until someone runs that platform — and the DX11 build is the only one anyone here runs
/// daily. The five branches are `TPenStyle`: solid, dash, dot, dash-dot, dash-dot-dot.
///
/// The regression this exists for actually shipped: the shaders had three patterns for five kinds,
/// so a figure drawn in Moonbot as a dash came back dash-dot-dot.
#[test]
fn every_backend_draws_all_five_line_styles() {
    const BACKENDS: &[&str] = &[
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_hline.wgsl",
        "chartdx/shaders/native_seg.wgsl",
    ];
    for rel in BACKENDS {
        let src = code_only(&read_src(rel));
        assert!(
            src.contains("pattern_on"),
            "{rel} does not go through the shared pattern function"
        );
        // One branch per style: four thresholds plus the fall-through.
        for cut in ["0.5", "1.5", "2.5", "3.5"] {
            assert!(
                src.contains(&format!("style < {cut}")),
                "{rel} is missing the style < {cut} branch — a line kind draws as another"
            );
        }
        // And the caller passes distance along the line, not a boolean test of its own.
        assert!(
            !src.contains("style >= 0.5"),
            "{rel} still tests the style inline instead of asking `pattern_on`"
        );
    }
}

/// Changing a marker scalar on one backend must not silently change its appearance there alone.
#[test]
fn marker_constants_match_across_shader_backends() {
    let backends = [
        (
            "chartdx/shaders/order_lines.hlsl",
            "static const float ",
            "",
        ),
        ("chartdx/shaders/chart_native.metal", "constant float ", ""),
        ("chartdx/shaders/native_marker.wgsl", "const ", ": f32"),
    ];
    let sources =
        backends.map(|(path, prefix, suffix)| (path, prefix, suffix, code_only(&read_src(path))));
    for name in [
        "GEM_FACET_GAP",
        "GEM_LEFT_SHADE",
        "GEM_TWO_PI",
        "ARROW_RIM_FRAC",
        "ARROW_RIM_SHADE",
        "ARROW_CLUSTER_GROW",
        "ARROW_CLUSTER_GROW_CAP",
    ] {
        let values = sources.each_ref().map(|(path, prefix, suffix, source)| {
            let declaration = format!("{prefix}{name}{suffix}");
            let tail = source
                .lines()
                .find_map(|line| line.trim().strip_prefix(&declaration))
                .unwrap_or_else(|| panic!("{path}: missing {name} declaration"));
            let value = tail
                .trim_start()
                .strip_prefix('=')
                .and_then(|value| value.split_once(';').map(|(value, _)| value.trim()))
                .unwrap_or_else(|| panic!("{path}: malformed {name} declaration"));
            value
                .parse::<f32>()
                .unwrap_or_else(|error| panic!("{path}: invalid {name} value {value}: {error}"))
        });
        for ix in 1..values.len() {
            assert_eq!(
                values[0], values[ix],
                "{name} differs between {} and {}",
                sources[0].0, sources[ix].0
            );
        }
    }
}

/// All three backends must PIN a flagged segment to the plot.
///
/// The exit line a running position is managed by is drawn on the plot's edge once its price leaves
/// the visible band, so it stays visible and grabbable at any zoom. The flag rides a spare slot of
/// an instance every backend already uploads, so a backend that never learned the branch compiles,
/// uploads and draws exactly as before — and silently clips the line away again on that platform
/// alone, while the hit test on the same platform still grabs at the edge. Nothing else catches it:
/// no test here compiles a shader, and DX11 is the only backend anyone runs daily.
#[test]
fn every_backend_pins_a_flagged_segment_to_the_plot() {
    // Each backend spells the plot's top edge in its own syntax, and the bound is asserted in full:
    // the CPU mirror (`order_geometry::pin_line_y`) subtracts NOTHING from it, on purpose, because
    // the only thing available to inset by is the thickness — a user setting the highlight scales by
    // 1.7 — and neither the hit test nor the label column has that number. A backend that insets
    // moves the line away from where both of them look for it.
    const BACKENDS: &[(&str, &str)] = &[
        (
            "chartdx/shaders/order_lines.hlsl",
            "float lo = cv_bounds.y;",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "float lo = cv.bounds.y;",
        ),
        ("chartdx/shaders/native_seg.wgsl", "let lo = cv.bounds.y;"),
    ];
    for (path, low_bound) in BACKENDS {
        // Comments stripped, as the sibling style test does: every one of these shaders carries a
        // paragraph about the pin, and a test that greps prose passes on a deleted branch.
        let src = code_only(&read_src(path));
        assert!(
            src.contains("s.m.w >= 0.5"),
            "{path}: no pin branch — a flagged exit line is clipped away instead of held at the edge"
        );
        for endpoint in ["clamp(a.y", "clamp(b.y"] {
            assert!(
                src.contains(endpoint),
                "{path}: `{endpoint}` is not pinned — both ends must be, or a pinned line tilts                  instead of staying flat"
            );
        }
        assert!(
            src.contains(low_bound),
            "{path}: the pin must hold the line at the plot's own edge (`{low_bound}`), with no              inset the hit test and the labels cannot match"
        );
    }
}

/// All three backends must extend a RAY along its own direction.
///
/// The instance carries three extend modes, and two of them look alike from Rust: `1` moves the far
/// end in TIME while keeping its price — which is right for an order line and turns any sloped
/// figure horizontal — and `2` extrapolates through the second point. A backend that never learned
/// the second one draws a ray as a flat line to the right edge, at the origin's price. Nothing else
/// catches that: the geometry is built, uploaded and drawn, every test passes, and only the pixels
/// on that one platform are wrong — and DX11 is the only backend anyone here runs daily.
#[test]
fn every_backend_extends_a_ray_along_its_direction() {
    const BACKENDS: &[&str] = &[
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_seg.wgsl",
    ];
    for path in BACKENDS {
        let src = read_src(path);
        assert!(
            src.contains("1.5"),
            "{path}: no ray branch — the extend mode is not distinguished from the order line's"
        );
        assert!(
            src.contains("normalize(d"),
            "{path}: a ray's far end must be pushed along the a->b direction"
        );
        assert!(
            src.contains("b_raw - a_raw"),
            "{path}: the direction must come from the UNSNAPPED points; a one-pixel round over the \
             ray's reach visibly tilts the line"
        );
    }
}

/// Evaluate the shaders' plot-exit calculation, checking its source before numeric replay.
/// Unknown expressions fail closed so a shader rewrite cannot silently use a stale CPU mirror.
fn shader_ray_reach(src: &str, a: [f32; 2], d: [f32; 2], bounds: [f32; 4], thickness: f32) -> f32 {
    let src = braced_body(src, "seg_vertex(").replace("cv_bounds", "cv.bounds");
    let compact: String = src
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '{' && *c != '}')
        .collect();
    assert!(
        compact.contains("unit=normalize(d+float2(1e-6,0.0));")
            || compact.contains("unit=normalize(d+vec2<f32>(1e-6,0.0));")
    );
    assert!(compact.contains("half_width=max(s.m.x,1.0)*0.5;"));
    assert!(
        compact.contains("lo=cv.bounds.xy-half_width;")
            || compact.contains("lo=cv.bounds.xy-vec2<f32>(half_width);")
    );
    assert!(
        compact.contains("hi=cv.bounds.xy+cv.bounds.zw+half_width;")
            || compact.contains("hi=cv.bounds.xy+cv.bounds.zw+vec2<f32>(half_width);")
    );
    assert!(
        compact.contains("edge=float2(unit.x>0.0?hi.x:lo.x,unit.y>0.0?hi.y:lo.y);")
            || compact.contains("edge=select(lo,hi,unit>vec2<f32>(0.0));")
    );
    assert!(
        compact.contains("exit=float2(1e30,1e30);")
            || compact.contains("exit=vec2<f32>(1e30,1e30);")
    );
    for axis in ["x", "y"] {
        assert!(compact.contains(&format!(
            "if(unit.{axis}!=0.0)exit.{axis}=(edge.{axis}-a.{axis})/unit.{axis};"
        )));
    }
    assert!(
        compact.contains("b=a+unit*reach;")
            || compact.contains("b=select(b_snapped,a+unit*reach,ray);")
    );
    let expression = compact
        .split_once("reach=")
        .expect("ray reach assignment")
        .1
        .split_once(';')
        .expect("ray reach terminator")
        .0;
    let margin = expression
        .strip_prefix("max(min(exit.x,exit.y),0.0)+")
        .expect("supported plot-exit reach")
        .parse::<f32>()
        .expect("numeric ray margin");
    let length = (d[0] + 1e-6).hypot(d[1]);
    let unit = [(d[0] + 1e-6) / length, d[1] / length];
    let mut exit = [1e30_f32; 2];
    let half_width = thickness.max(1.0) * 0.5;
    for axis in 0..2 {
        if unit[axis] != 0.0 {
            let edge = bounds[axis]
                + if unit[axis] > 0.0 {
                    bounds[axis + 2] + half_width
                } else {
                    -half_width
                };
            exit[axis] = (edge - a[axis]) / unit[axis];
        }
    }
    exit[0].min(exit[1]).max(0.0) + margin
}

/// Two days left of a one-hour viewport used to end the ray at x=-13678, wholly offscreen.
/// Also cover legacy Ray directions and an offset pane: reach must pass every visible point
/// while the reach step still starts at the origin, never at a point behind it. (The clip that
/// follows moves the drawn start to the target's edge; see
/// `every_backend_clips_both_segment_ends_to_the_target`.)
#[test]
fn every_backend_ray_reaches_the_viewport_from_a_distant_origin() {
    for path in [
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_seg.wgsl",
    ] {
        let src = code_only(&read_src(path));
        assert!(src.contains("a + unit * reach"));
        assert!(src.contains("* reach"));
        for offset in [[0.0_f32, 0.0], [120.0, 80.0]] {
            let bounds = [offset[0], offset[1], 600.0, 400.0];
            // origin, direction, last visible point along that direction (plot-local pixels).
            for (origin, d, exit) in [
                ([-28_800.0, 200.0], [14_400.0, 0.0], [600.0, 200.0]),
                ([30_000.0, 200.0], [-1.0, 0.0], [0.0, 200.0]),
                ([300.0, -28_800.0], [0.0, 1.0], [300.0, 400.0]),
                ([300.0, 30_000.0], [0.0, -1.0], [300.0, 0.0]),
                ([-30_000.0, -30_000.0], [1.0, 1.0], [400.0, 400.0]),
                ([250.0, 200.0], [14_400.0, 0.0], [600.0, 200.0]),
            ] {
                let a = [origin[0] + offset[0], origin[1] + offset[1]];
                let reach = shader_ray_reach(&src, a, d, bounds, 1.0);
                let needed = (exit[0] - origin[0]).hypot(exit[1] - origin[1]);
                assert!(
                    reach > needed,
                    "{path}: origin {origin:?}, direction {d:?}: reach {reach} stops before plot exit {needed}"
                );
                // The shader extends only b; its unsnapped direction and original a stay intact.
                let direction_len = (d[0] + 1e-6).hypot(d[1]);
                let b = [
                    a[0] + (d[0] + 1e-6) / direction_len * reach,
                    a[1] + d[1] / direction_len * reach,
                ];
                if d[1] == 0.0 && d[0] > 0.0 {
                    assert!(b[0] > offset[0] + 600.0, "{path}: ray misses right edge");
                    assert!(b[0] <= offset[0] + 602.0, "{path}: oversized ray endpoint");
                    assert_eq!(b[1], a[1]);
                    assert_eq!(a[0].min(b[0]), a[0], "{path}: ray extends left of origin");
                }
            }
        }
    }
}

/// Reintroducing the one-day aim length makes narrow-zoom quads many screens long and flicker.
/// Check the default and fifteen-minute windows during a pan, with inside and distant origins.
#[test]
fn every_backend_horizontal_ray_ends_just_past_the_plot_at_each_zoom() {
    for path in [
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_seg.wgsl",
    ] {
        let src = code_only(&read_src(path));
        for window_ms in [900_000.0_f32, moon_chart::view::initial_window_ms(None)] {
            for width in [180.0_f32, 600.0, 1920.0] {
                let bounds = [120.0, 80.0, width, 400.0];
                let scale = width / window_ms;
                let d = [86_400_000.0 * scale, 0.0];
                for origin_ms in [window_ms * 0.25, -2.0 * 86_400_000.0] {
                    for scroll_px in [-30.0_f32, -0.5, 0.0, 0.5, 30.0] {
                        let a = [bounds[0] + origin_ms * scale + scroll_px, 280.0];
                        let b = [a[0] + shader_ray_reach(&src, a, d, bounds, 1.0), a[1]];
                        let right = bounds[0] + width;
                        assert!(b[0] > right && b[0] <= right + 2.0, "{path}: {b:?}");
                        assert!(a[0].max(bounds[0]) < right && b[0] > right);
                    }
                }
            }
        }
    }
}

/// Clipping a regular Ray's off-screen endpoint must retain every visible point on its slope.
/// An incorrect exit edge or a changed direction would truncate or tilt these independently
/// specified spans, including vertical, leftward and outside-origin rays.
#[test]
fn every_backend_regular_ray_keeps_its_visible_span() {
    let bounds = [120.0_f32, 80.0, 600.0, 400.0];
    for path in [
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_seg.wgsl",
    ] {
        let src = code_only(&read_src(path));
        for (a, d, first, last) in [
            ([220.0, 180.0], [2.0, 1.0], [220.0, 180.0], [720.0, 430.0]),
            ([-280.0, -120.0], [2.0, 1.0], [120.0, 80.0], [720.0, 380.0]),
            ([820.0, 180.0], [-2.0, 1.0], [720.0, 230.0], [220.0, 480.0]),
            ([420.0, -120.0], [0.0, 1.0], [420.0, 80.0], [420.0, 480.0]),
            ([420.0, 680.0], [0.0, -1.0], [420.0, 480.0], [420.0, 80.0]),
        ] {
            let reach = shader_ray_reach(&src, a, d, bounds, 1.0);
            let length = (d[0] + 1e-6).hypot(d[1]);
            let unit = [(d[0] + 1e-6) / length, d[1] / length];
            let b = [a[0] + unit[0] * reach, a[1] + unit[1] * reach];
            for point in [first, last] {
                let relative = [point[0] - a[0], point[1] - a[1]];
                let along = relative[0] * unit[0] + relative[1] * unit[1];
                let across = relative[0] * unit[1] - relative[1] * unit[0];
                assert!(along >= -0.01 && along < reach, "{path}: lost {point:?}");
                assert!(across.abs() < 0.01, "{path}: changed slope at {point:?}");
            }
            assert!(
                (b[0] - last[0]).hypot(b[1] - last[1]) <= 3.0,
                "{path}: {b:?}"
            );
        }
        // The centre line is above the plot; its four-pixel stroke still covers the top row.
        // Clipping against the unexpanded centre-line bounds would stop it before the right edge.
        let a = [100.0, 79.5];
        let reach = shader_ray_reach(&src, a, [600.0, -0.5], bounds, 4.0);
        assert!(
            reach > 620.0 && reach < 624.0,
            "{path}: lost a grazing thick ray"
        );
    }
}

/// Every backend must clip a segment to the render target at BOTH ends, not just a ray's far end.
///
/// A horizontal ray's origin is where its level was born: a 24-hour extreme on a 30-minute window
/// sits tens of thousands of pixels left of the plot. With only the far end trimmed, the quad kept
/// that length and dropped out of whole frames on DX11 — the auto figures' max/min line blinked
/// on and off as the live edge moved it a pixel (24.11.2026), while the same level drawn full-width
/// through the hline pass stayed put. Removing the clip from one backend compiles, passes every
/// other test, and comes back only as that blink on that platform; so does dropping the carried
/// dash phase, as a pattern that crawls along the line instead of riding with the chart.
///
/// The source is checked first, statement by statement and in order, so that the numeric replay
/// below describes what every backend actually runs; a rewrite of the clip fails closed here until
/// the replay is brought along with it.
#[test]
fn every_backend_clips_both_segment_ends_to_the_target() {
    for path in [
        "chartdx/shaders/order_lines.hlsl",
        "chartdx/shaders/chart_native.metal",
        "chartdx/shaders/native_seg.wgsl",
    ] {
        let src = code_only(&read_src(path));
        let compact = |s: &str| -> String {
            s.replace("cv_resolution", "cv.resolution")
                .replace("vec2<f32>", "float2")
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect()
        };
        // `braced_body` keeps the signature and the outer braces; compare what is inside them.
        let helper = compact(braced_body(&src, "seg_clip_axis("));
        let helper = helper
            .split_once('{')
            .and_then(|(_, inner)| inner.strip_suffix('}'))
            .unwrap_or_else(|| panic!("{path}: seg_clip_axis has no body"));
        assert!(
            helper
                == "if(d!=0.0){floatta=(lo-p)/d;floattb=(hi-p)/d;returnfloat2(max(t.x,min(ta,tb)),min(t.y,max(ta,tb)));}return(p<lo||p>hi)?float2(t.x,-1.0):t;"
                || helper
                    == "if(d!=0.0){letta=(lo-p)/d;lettb=(hi-p)/d;returnfloat2(max(t.x,min(ta,tb)),min(t.y,max(ta,tb)));}if(p<lo||p>hi){returnfloat2(t.x,-1.0);}returnt;",
            "{path}: seg_clip_axis no longer matches the replayed clip: {helper}"
        );
        let all = compact(&src);
        assert!(
            all.contains("SEG_PATTERN_PERIOD=240.0;")
                || all.contains("SEG_PATTERN_PERIOD:f32=240.0;"),
            "{path}: the dash period the replay carries the phase by"
        );
        let body = compact(braced_body(&src, "seg_vertex("));
        let mut at = 0;
        for step in [
            "reach_err=(max(abs(a.x),abs(a.y))+max(abs(b.x),abs(b.y)))*1e-6;",
            "margin=max(s.m.x,1.0)*0.5+2.0+reach_err;",
            "full=b-a;",
            "vis=seg_clip_axis(a.x,full.x,-margin,cv.resolution.x+margin,float2(0.0,1.0));",
            "vis=seg_clip_axis(a.y,full.y,-margin,cv.resolution.y+margin,vis);",
            "if(vis.y<vis.x){b=a;}else{",
            "dist0=",
            "length(full)*vis.x",
            "SEG_PATTERN_PERIOD",
            "if(vis.y<1.0){b=a+full*vis.y;}",
            "if(vis.x>0.0){a=a+full*vis.x;}",
            "dist0+len*along",
        ] {
            let found = body[at..].find(step).unwrap_or_else(|| {
                panic!("{path}: seg_vertex lost (or reordered) the clip step `{step}`")
            });
            at += found + step.len();
        }
    }

    // The replay of the clip the source was just checked against, in f32 like the shaders.
    let res = [1920.0_f32, 1080.0];
    let clip = |a: [f32; 2], b: [f32; 2], thickness: f32| -> Option<([f32; 2], [f32; 2], f32)> {
        let reach_err = (a[0].abs().max(a[1].abs()) + b[0].abs().max(b[1].abs())) * 1e-6;
        let margin = thickness.max(1.0) * 0.5 + 2.0 + reach_err;
        let full = [b[0] - a[0], b[1] - a[1]];
        let axis = |p: f32, d: f32, lo: f32, hi: f32, t: (f32, f32)| {
            if d != 0.0 {
                let (ta, tb) = ((lo - p) / d, (hi - p) / d);
                (t.0.max(ta.min(tb)), t.1.min(ta.max(tb)))
            } else if p < lo || p > hi {
                (t.0, -1.0)
            } else {
                t
            }
        };
        let vis = axis(a[0], full[0], -margin, res[0] + margin, (0.0, 1.0));
        let vis = axis(a[1], full[1], -margin, res[1] + margin, vis);
        (vis.1 >= vis.0).then(|| {
            let at = |t: f32| [a[0] + full[0] * t, a[1] + full[1] * t];
            let dist0 = (full[0].hypot(full[1]) * vis.0) % 240.0;
            let end = if vis.1 < 1.0 { at(vis.1) } else { b };
            let start = if vis.0 > 0.0 { at(vis.0) } else { a };
            (start, end, dist0)
        })
    };

    // A horizontal ray born far left of the plot, its far end already trimmed by the reach step to
    // just past a plot whose right edge sits inside the target: the drawn start lands just outside
    // the target's left edge at the same row, and the unclipped far end does not move at all.
    for origin in [-60_000.0_f32, -2.0e6, -1.0e8] {
        let (a, b, dist0) = clip([origin, 400.0], [1500.5, 400.0], 1.0).expect("crosses the view");
        assert!(
            a[0] < 0.0 && a[0] > -400.0,
            "far ray from {origin} starts at {a:?}"
        );
        assert_eq!((a[1], b), (400.0, [1500.5, 400.0]), "far ray from {origin}");
        // The dash pattern stays anchored to the origin: at screen x the phase is (x - origin).
        let x = 500.0_f32;
        let clipped = (dist0 + (x - a[0])) % 240.0;
        let whole = ((x - origin) as f64).rem_euclid(240.0) as f32;
        let drift = (clipped - whole).abs().min(240.0 - (clipped - whole).abs());
        assert!(
            drift < 1.0 + origin.abs() * 2e-7,
            "far ray from {origin}: phase {clipped} vs {whole}"
        );
    }
    // Wholly outside the target: nothing to draw, so the quad collapses.
    assert!(clip([-500.0, -500.0], [-400.0, -300.0], 1.0).is_none());
    assert!(clip([100.0, -50.0], [900.0, -50.0], 1.0).is_none());
    // A sloped segment through the target keeps its slope and ends at the margins.
    let (a, b, _) = clip([-1000.0, -500.0], [3000.0, 1500.0], 1.0).expect("crosses the view");
    for p in [a, b] {
        assert!(
            (p[1] - (-500.0 + (p[0] + 1000.0) * 0.5)).abs() < 0.01,
            "slope moved at {p:?}"
        );
        assert!(p[0] >= -3.0 && p[0] <= res[0] + 3.0 && p[1] >= -3.0 && p[1] <= res[1] + 3.0);
    }
    // A segment inside the target is left as it is.
    let inside = clip([100.0, 200.0], [800.0, 600.0], 2.0).expect("inside");
    assert_eq!(inside, ([100.0, 200.0], [800.0, 600.0], 0.0));
}

/// Prepare must hand the price auto-fit the two bands SEPARATELY, through `fit_band`.
///
/// This is the one link in the chain no unit test can reach: `moon-ui-gpui` is a binary crate, so
/// the rule itself lives in `moon-chart` where it can be tested and only its CALL is here. The rule
/// exists because the two spans mean different things — trades and order lines are inside the
/// window, the last price and the order-book band merely have to stay on screen — and unioning them
/// before the fit destroys the distinction. A view panned off the data then sizes itself to a
/// reference that is not on screen: measured, a settled 2.4% window snapped to 1.2% against the book
/// band, and to 0.06% against the bare last price, in a single frame. Restoring the union compiles,
/// passes every unit test, and shows up only as the price scale jumping when the chart crosses the
/// live edge.
#[test]
fn the_price_fit_is_told_what_the_window_holds_and_what_only_has_to_be_visible() {
    let src = code_only(&read_src("chartdx/data_state/market.rs"));
    // Argument ORDER is pinned, not just the call: the two spans have the same type, and swapping
    // them type-checks while inverting the rule.
    assert!(
        src.contains("fit_band(window_data, reference, use_reference)"),
        "prepare no longer asks `fit_band` what the price fit should cover, in that order"
    );
    assert!(
        src.contains("let window_data =") && src.contains("let reference ="),
        "the reference band must be built apart from the window's own data"
    );
    // The candle band and the order band must be joined through the BOUNDED admission, never through
    // a plain union. `union_range` here compiles, type-checks and passes every unit test, and shows up
    // only as one order with a distant target squeezing every candle into a corner — with the
    // translucent entry-to-sell panic zone then covering the whole pane, which is what the user
    // reported as "something painted the chart red". The rule itself is unit-tested in `moon-chart`;
    // only its CALL can be pinned here.
    assert!(
        src.contains("admit_order_band(tick_price, pr.cached_order_price)"),
        "the order band is unioned into the candle band again, so one distant order target can squash \
         the candles to a hairline"
    );
    // And the fallback test is TWO things joined by OR: following the live edge, or never having had
    // window data. `&&` would strip the reference from every live pane; testing the view's current
    // scale instead of the data would switch the fallback off one frame after the first fit and
    // latch a data-less pane onto that first hairline band.
    assert!(
        src.contains("pane.view.follow || !pr.saw_window_data"),
        "a pane that has never had window data is not allowed to fall back to the reference band"
    );
    // The other link no unit test can reach: the ceiling on a view framed ahead of now depends on the
    // plot width and the X scale, and both change without any pan (a resize, a Shift+MMB scale sync). Prepare
    // is the only place that sees all three, so it has to re-apply it or the live edge ends up off
    // the left of the plot with nothing on screen to navigate back by.
    assert!(
        src.contains("clamp_future_anchor("),
        "prepare no longer re-applies the future-pan ceiling"
    );
}

/// The platform pairs presses per WINDOW, from timing and cursor distance alone, and never asks
/// which element was hit. So a press landing on a chart can carry `click_count == 2` while press
/// one closed a DIFFERENT chart with its × — the stack reflow moves the next slot under the
/// cursor, and the default `LeftDouble` buy gesture fires on a chart the user only meant to close.
/// Every chart press must be counted through the panel's own `ClickSeries` first; a handler
/// reading `e.click_count` for anything but that call brings the accidental order straight back.
#[test]
fn chart_presses_are_counted_per_panel_before_a_gesture_reads_them() {
    let source = code_only(&read_src("panels/chart/render_input.rs"));
    for signature in [
        "pub(super) fn mouse_down_left(",
        "pub(super) fn mouse_down_right(",
        "pub(super) fn mouse_down_middle(",
        "pub(super) fn mouse_down_side(",
    ] {
        let body = braced_body(&source, signature);
        // Substring, not a formatted call: `rustfmt` splits this call across lines as its argument
        // list grows, and a check that reads the arguments would pass or fail on line breaks.
        assert!(
            body.contains("press_count("),
            "{signature}: presses must be counted by this panel before a gesture matches them"
        );
        // Placement must sit behind the `Option` `press_count` returns, so a press that belongs to
        // a chart closing reaches no gesture at all — not even a single-press binding on the middle
        // button or a modifier, which never looks at a count.
        assert!(
            body.contains("clicks.is_some_and("),
            "{signature}: order placement must be gated on the counted press, not called outright"
        );
        let call = chain_between(body, "try_place_order_click(", ")", signature);
        assert!(
            !call.contains("e.click_count"),
            "{signature}: order placement must read this panel's own count, not the window's"
        );
    }
}

/// Every per-tab chart setting must reach the tab through `apply_tab_setting`, never by writing the
/// global default in `layout.toml` directly.
///
/// The graphics popup did exactly that until the settings became per tab, and the shape of a
/// regression is a one-line convenience — "just set `b.layout.chart_graphics` here" — which still
/// looks correct on the source tab and silently changes every OTHER window's charts.
#[test]
fn the_chart_popups_write_their_settings_through_the_tab_spec() {
    for (module, global) in [
        ("chart_tabs/graphics_popup.rs", "b.layout.chart_graphics ="),
        ("chart_tabs/candle_popup.rs", "b.layout.candle_view ="),
    ] {
        let source = code_only(&read_src(module));
        assert!(
            source.contains("self.apply_tab_setting(StackSetting::"),
            "{module}: the popup must apply its setting to the target tab, not to a global"
        );
        assert!(
            !source.contains(global),
            "{module}: only the shared ⧉ walk may write the global default these tabs inherit"
        );
    }
}

/// A chart popover that hosts a colour picker or a dropdown must not close on an outside click.
///
/// Both paint their palette or menu in a deferred layer of their own, outside the popover's box,
/// and the popover's `on_mouse_down_out` is bounds-based in the capture phase: the click that picks
/// a colour or an item reads as "outside", the popover closes, and the pick never lands. That is
/// how the ladder highlight's colour swatch shipped in the graphics popup (#1311) — every click on
/// the palette shut the popup and stored nothing.
///
/// The unit is a popup MODULE, not a file: a top-level `chart_tabs/*.rs` file on its own, or a
/// whole first-level folder (`labels_popup/` builds its popover in `mod.rs` and its dropdowns in
/// `rows.rs`). It is a source check, so it is as coarse as one: a module holding two popovers
/// passes when either carries the flag.
#[test]
fn a_chart_popover_with_a_picker_or_dropdown_ignores_outside_clicks() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    rust_sources(&root.join("chart_tabs"), &mut files);
    let mut modules: std::collections::BTreeMap<String, String> = Default::default();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .expect("a chart_tabs source sits under src")
            .to_string_lossy()
            .replace('\\', "/");
        let mut parts = rel.split('/');
        let unit = match (parts.next(), parts.next(), parts.next()) {
            (Some(tabs), Some(dir), Some(_)) => format!("{tabs}/{dir}/"),
            _ => rel.clone(),
        };
        let source = code_only(&read_src(&rel));
        modules.entry(unit).or_default().push_str(&source);
    }
    let mut checked = Vec::new();
    for (unit, source) in &modules {
        let deferred = ["ColorPicker::new(", "MoonDropdown::new("]
            .iter()
            .any(|ctor| source.contains(ctor));
        if !(deferred && source.contains("MoonPopover::new(")) {
            continue;
        }
        checked.push(unit.as_str());
        assert!(
            source.contains(".overlay_closable(false)"),
            "{unit}: a popover holding a picker or dropdown must keep `.overlay_closable(false)`"
        );
    }
    for known in [
        "chart_tabs/graphics_popup.rs",
        "chart_tabs/volumes_popup.rs",
        "chart_tabs/labels_popup/",
    ] {
        assert!(
            checked.contains(&known),
            "{known} must be found by the walk, or it checks less than it claims: {checked:?}"
        );
    }
}

/// Every crosshair place name fits whole in the shared dropdown width, in every shipped language.
///
/// The three crosshair rows of the chart-graphics popup share one dropdown width (`SPOT_DD_W`),
/// so the rows line up. MoonUI draws the trigger monospaced at the control tier's 14 px: a name
/// costs 0.6 × 14 px per cell (two for a CJK character), plus the two-cell caret and 14 px of
/// padding. The key list is read from the enum's own `locale_key`, so a new place is checked too.
///
/// Breakage: a longer translation, or a narrower constant, would cut one language's name with an
/// ellipsis while every other language still reads whole.
#[test]
fn crosshair_place_names_fit_their_dropdown_in_every_language() {
    const CELL_PX: f32 = 0.6 * 14.0;
    const CARET_CELLS: usize = 2;
    const PAD_PX: f32 = 14.0;
    let rows = read_src("chart_tabs/graphics_popup/cursor_rows.rs");
    let width = parse_f32_const(&rows, "SPOT_DD_W").expect("SPOT_DD_W is a plain literal");
    let spots = read_core_src("config/layout/cursor_labels.rs");
    let keys: Vec<&str> = spots
        .split('"')
        .filter(|part| part.starts_with("chart.graphics.cursor_spot."))
        .collect();
    assert_eq!(keys.len(), 11, "every place names its dictionary key");
    // CJK ideographs and their punctuation (U+2E80..U+9FFF, which takes in U+3000..U+303F) and
    // full-width forms such as `，` take two cells; Vietnamese reads as precomposed letters, one each.
    let wide = |c: char| matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{FF00}'..='\u{FFEF}');
    // The width only means something if the rows draw with it, at the tier the 14 px assumes.
    let code = code_only(&rows);
    assert!(
        code.contains(".trigger_width_scaled(SPOT_DD_W)")
            && code.contains(".trigger_size(MoonButtonSize::density(cx))"),
        "cursor_rows.rs: the dropdowns must draw at SPOT_DD_W on the density tier this test assumes"
    );
    for lang in SHIPPED {
        for key in &keys {
            let name = locale_value("shell", lang, key);
            let cells: usize = name.chars().map(|c| if wide(c) { 2 } else { 1 }).sum();
            let need = (cells + CARET_CELLS) as f32 * CELL_PX + PAD_PX;
            assert!(
                need <= width,
                "{lang} {key} = {name:?} needs {need} px, the dropdown has {width}"
            );
        }
    }
}

/// Every current-price level caption home fits whole in its dropdown, in every shipped language.
///
/// Same measure as the crosshair places above: monospaced trigger at the control tier's 14 px,
/// 0.6 × 14 px a cell (two for a CJK character), the two-cell caret and 14 px of padding. The keys
/// come from `PriceLevelLabel::locale_key`, so a new home is checked too.
///
/// Breakage: a longer translation, or a narrower `LEVEL_DD_W`, would cut one language's home with
/// an ellipsis while the others still read whole.
#[test]
fn price_level_caption_homes_fit_their_dropdown_in_every_language() {
    const CELL_PX: f32 = 0.6 * 14.0;
    const CARET_CELLS: usize = 2;
    const PAD_PX: f32 = 14.0;
    let row = read_src("chart_tabs/graphics_popup/level_row.rs");
    let width = parse_f32_const(&row, "LEVEL_DD_W").expect("LEVEL_DD_W is a plain literal");
    let graphics = read_core_src("config/layout/graphics.rs");
    let keys: Vec<&str> = graphics
        .split('"')
        .filter(|part| part.starts_with("chart.graphics.price_level_spot."))
        .collect();
    assert_eq!(keys.len(), 5, "every home names its dictionary key");
    let wide = |c: char| matches!(c, '\u{2E80}'..='\u{9FFF}' | '\u{FF00}'..='\u{FFEF}');
    let code = code_only(&row);
    assert!(
        code.contains(".trigger_width_scaled(LEVEL_DD_W)")
            && code.contains(".trigger_size(MoonButtonSize::density(cx))"),
        "level_row.rs: the dropdown must draw at LEVEL_DD_W on the density tier this test assumes"
    );
    for lang in SHIPPED {
        for key in &keys {
            let name = locale_value("shell", lang, key);
            let cells: usize = name.chars().map(|c| if wide(c) { 2 } else { 1 }).sum();
            let need = (cells + CARET_CELLS) as f32 * CELL_PX + PAD_PX;
            assert!(
                need <= width,
                "{lang} {key} = {name:?} needs {need} px, the dropdown has {width}"
            );
        }
    }
}

/// A chart host shows ONE overlay at a time, and that has to be structural rather than remembered.
///
/// Both hosts used to carry a `bool` per popup, and nothing in the code kept them apart: two of the
/// six — the labels popup, which must keep `overlay_closable(false)` because its dropdown menus
/// paint in their own deferred layers, and the drawing-tool panel, whose dismiss layer sits under
/// the button row — simply stayed on screen under whatever opened next. The fix is one
/// `PopupSlot` per host, so the regression to catch is a new `..._popup_open: bool` field bringing
/// an independent flag back.
#[test]
fn a_chart_host_shows_one_overlay_at_a_time() {
    for module in [
        "chart_tabs/mod.rs",
        "chart_tabs/detached_host/mod.rs",
        "chart_tabs/settings.rs",
    ] {
        let source = code_only(&read_src(module));
        assert!(
            !source.contains("_popup_open: bool"),
            "{module}: chart overlays go through the one PopupSlot, never a flag of their own"
        );
    }
    // The slot's own guarantee: opening reports what it displaced, so the caller can settle it, and
    // hiding checks ownership so a late close report cannot shut the popup that replaced it.
    let slot = code_only(&read_src("chart_tabs/popup_slot.rs"));
    assert!(
        slot.contains("self.current.replace(popup).filter(|prev| *prev != popup)"),
        "popup_slot.rs: showing a popup must name the one it displaced"
    );
    assert!(
        slot.contains("if self.current != Some(popup)"),
        "popup_slot.rs: hiding must be a no-op unless that popup is the one showing"
    );
    // Every popover on a host routes its open/close report through the slot rather than a setter of
    // its own, which is what makes the exclusion hold for all of them at once. `report_chart_popup`
    // is the two-way form; the ⚙ popover reports its halves separately because closing it also has
    // to hand back the keyboard, which needs a window the shared form does not carry. Either way
    // the slot is what hears it — a popover flipping a flag of its own is what fails here.
    for module in [
        "chart_tabs/common.rs",
        "chart_tabs/candle_popup.rs",
        "chart_tabs/graphics_popup.rs",
        "chart_tabs/history_popup.rs",
        "chart_tabs/volumes_popup.rs",
        "chart_tabs/labels_popup/mod.rs",
    ] {
        let source = code_only(&read_src(module));
        let both_halves = source.contains("open_chart_popup(ChartPopup::")
            && source.contains("close_chart_popup(ChartPopup::");
        assert!(
            source.contains("report_chart_popup(ChartPopup::") || both_halves,
            "{module}: the popover must report open and close to the shared slot"
        );
    }
}

/// The durable trade-history query must read the PANEL's effective graphics settings, must NOT be
/// narrowed by the trade-kind checkboxes, and must skip the round trip when both are clear.
///
/// Three rules at one call site. Reading `layout.chart_graphics` would load one tab's answer into
/// another's chart now that the popup is per tab. Narrowing the SQL by the checkboxes is the subtler
/// error: the row cap is applied AFTER the predicate, so hiding one kind frees slots under it and
/// silently changes which trades the history holds — `ChartTradeRecord::emulator` is carried per row
/// precisely so the drawing filter, and only it, answers to those boxes. And with both boxes clear
/// nothing would be drawn from the set at all, which is the one case worth not reading.
#[test]
fn the_durable_history_query_reads_the_panel_s_own_graphics_settings() {
    let source = code_only(&read_src("panels/chart/report_trades.rs"));
    assert!(
        source.contains("self.effective_chart_graphics(cx)"),
        "the history query must resolve this panel's override rather than the global default"
    );
    assert!(
        !source.contains("layout.chart_graphics"),
        "the history query must not reach past the panel to the global default"
    );
    assert!(
        !source.contains("f.emulator = None") && !source.contains(".emulator = Some("),
        "the trade-kind checkboxes must not narrow the durable query — only the drawing filter \
         may answer to them"
    );
    assert!(
        source.contains("if !draws_any_kind {"),
        "both boxes clear must skip the read, or the panel pays for a set nobody draws"
    );
    let drawing = code_only(&read_src("chartdx/trade_history_sync.rs"));
    assert!(
        drawing.contains("trade_kind_visible(&self.chart_graphics, record.emulator)"),
        "the drawing filter is where the trade-kind checkboxes apply"
    );
}

/// A panel that stops showing its history target must drop it.
///
/// Every emptying path matters, but TTL expiry most of all: it is the only AUTOMATIC one, it is what
/// a retained COMPRESS slot does on a quiet market, and a target left behind there goes on starting a
/// durable read on every report generation for the rest of the session.
#[test]
fn an_emptied_chart_panel_drops_its_trade_history_target() {
    let refs = code_only(&read_src("panels/chart/refs.rs"));
    let ttl = braced_body(&refs, "pub(super) fn arm_ttl_timer(");
    assert!(
        ttl.contains("this.clear_history_target_if_unused(cx)"),
        "TTL expiry must drop the history target of a slot that now shows nothing"
    );
    let panel = code_only(&read_src("panels/chart/lifecycle.rs"));
    for signature in ["fn remove_pane(", "pub fn close_all_panes("] {
        let body = braced_body(&panel, signature);
        assert!(
            body.contains("self.clear_history_target_if_unused(cx)"),
            "{signature}: closing a market must drop the history target it leaves behind"
        );
    }
}

/// Turning the LAST trade kind back on must re-run the durable query, because the read was skipped
/// entirely while nothing was drawn and those rows are not in memory.
///
/// Ticking one box while the other is already on costs no read — the checkboxes filter at drawing
/// time — so this fires on the one transition that needs data, and on nothing else. TWO paths reach
/// a panel: its own override through the setter, and — for a panel that follows the global default —
/// a ⧉ press in another group window, which rewrites that default without ever walking this stack
/// and is heard only through the backend observer.
/// Hidden observers must refresh history immediately when their settings change.
#[test]
fn a_trade_kind_change_re_runs_the_durable_history_query() {
    let source =
        code_only(&(read_src("panels/chart/controls.rs") + &read_src("panels/chart/construct.rs")));
    let body = braced_body(&source, "pub fn set_chart_graphics(");
    assert!(
        body.contains("self.requery_trade_history_on_trade_kinds(cx)"),
        "set_chart_graphics must re-run the history query, or a re-ticked flag shows nothing"
    );
    let construct = code_only(&read_src("panels/chart/construct.rs"));
    for constructor in ["fn new_with_kind(", "fn new_addto("] {
        assert!(braced_body(&construct, constructor).contains("Self::from_chart("));
    }
    let body = braced_body(&construct, "fn from_chart(");
    let observer = braced_body(body, "cx.observe(&backend, |this, backend, cx|");
    assert!(
        !observer.contains("this.scene_visible.then(||")
            && observer.contains("chart_settings_sig(")
            && observer.contains("this.apply_settings_signature(settings_sig, cx)"),
        "the shared observer must always build and apply settings signatures"
    );
    let settings = code_only(&read_src("panels/chart/settings_sig.rs"));
    let apply = braced_body(&settings, "fn apply_settings_signature(");
    assert!(
        apply.contains("if signature != self.settings_sig {") && !apply.contains("scene_visible"),
        "the shared apply path must compare settings regardless of visibility"
    );
    let changed = braced_body(apply, "if signature != self.settings_sig {");
    assert!(
        changed.contains("self.settings_sig = signature")
            && changed.contains("self.requery_trade_history_on_trade_kinds(cx)"),
        "applying settings must adopt them and re-run the durable trade-kind query"
    );
}

/// Every path that puts a market on an AddToChart panel must also point that panel's durable trade
/// history at it.
///
/// The closed-trade arrows come from that history, and for a long time only Main ever asked for one:
/// the stack tiles showed a market with no history target, so their trade layer was empty and the
/// graphics popup's trade-kind checkboxes filtered a set that had never been loaded. `add_coin` has
/// three call paths — a live chart whose TTL is extended, a retained COMPRESS slot taken over by a
/// new detection, and a freshly created panel — and a fourth added later would reintroduce the gap.
#[test]
fn every_addtochart_market_gets_a_trade_history_target() {
    let source = code_only(&read_src("chart_tabs/add_stack.rs"));
    let helper = braced_body(&source, "fn show_market_with_history(");
    assert!(
        helper.contains(".add_coin(") && helper.contains(".track_history_scope("),
        "the helper must pair showing a market with requesting its durable history"
    );
    // Any receiver name, not just `panel.`: the crate writes this call as `p.`, `s.` and `panel.`
    // in different files, and a fourth path in another style would slip past a literal match.
    let outside = source.replace(helper, "");
    assert!(
        !outside.contains(".add_coin("),
        "a market may reach an AddToChart panel only through show_market_with_history, or its \
         chart draws no closed trades"
    );
    // A tile is showing the live edge; the FOCUSING entry point would jump it to the newest closed
    // trade, and `show_time_range` leaves that view manual for good.
    assert!(
        !helper.contains("apply_history_scope"),
        "a tile must request history without focusing, or a detect arrival tears it off the live edge"
    );
}

/// Protects the Moonbot shape of the order-move gestures: a CLICK on a price, on every button.
///
/// Two edits break it silently. Dropping the call from one button's press handler leaves that
/// button's binding recognised in the settings and dead on the chart — the defect this feature was
/// reported for. And routing the gesture back through `try_start_order_drag` makes it grab a line
/// when the press happens to land on one and move the whole side when it does not: two different
/// live trades behind the same hand movement, chosen by a few pixels.
#[test]
fn move_gestures_stay_a_click_on_every_button() {
    let source = code_only(&read_src("panels/chart/render_input.rs"));
    for button in ["Left", "Middle", "Right"] {
        assert!(
            source.contains(&format!("try_move_orders_click(TradeMouseButton::{button}")),
            "the {button} button must offer its press to the move gestures"
        );
    }
    // The two side buttons share one handler, which passes the button it read off the event, so
    // the literal above cannot see it.
    let side = braced_body(&source, "pub(super) fn mouse_down_side(");
    assert!(
        side.contains("try_move_orders_click(button"),
        "the side buttons must offer their press to the move gestures"
    );
    let trade = code_only(&read_src("panels/chart/trade.rs"));
    let drag = braced_body(&trade, "pub(super) fn try_start_order_drag(");
    assert!(
        !drag.contains("gesture_matches") && !drag.contains("move_gestures"),
        "dragging is the plain left grab; the gestures are the bulk move-to-price"
    );
    // The command itself: the terminal must not compute a destination per order.
    let click = braced_body(&trade, "pub(super) fn try_move_orders_click(");
    assert!(
        click.contains("resolve_move_gesture") && click.contains("move_orders_to_price"),
        "the gesture resolves against the bindings and sends one bulk command"
    );
}

/// Issue #668: `mouse_down_left` withholds only the band's own press, not every left
/// click while Sells-to-zone is armed. A return to `!sells_zone_mode` on any of the
/// five trading gates again blocks order-book placement and market entry.
///
/// Plausible breakage: one of `try_action_click` / `try_place_order_click` /
/// `try_move_orders_click` / `try_cancel_order_click` / `grab_order_line` reading
/// `!sells_zone_mode` again instead of `sells_zone_claims_press`.
#[test]
fn mouse_down_left_withholds_only_the_band_press() {
    let source = code_only(&read_src("panels/chart/render_input.rs"));
    let body = code_only(braced_body(&source, "pub(super) fn mouse_down_left("));
    assert!(
        body.contains("sells_zone_claims_press("),
        "the five trading gates must consult sells_zone_claims_press"
    );
    assert!(
        !body.contains("!sells_zone_mode"),
        "a !sells_zone_mode gate brings issue #668 back: no book placement while armed"
    );
}

/// Removing `engine.rs:ChartEngine::set_follow`'s historical guard must fail: the global Live flag
/// re-anchors a closed-trade window to now and leaves its old candles off-screen.
///
/// The flag is read out of the DATA STATE rather than off the engine: an engine is `Clone` over
/// shared handles, and the caption gates answer the same question from there, so a second copy on
/// the engine could disagree with the one everything else reads.
#[test]
fn historical_panels_make_the_engine_ignore_the_global_follow_flag() {
    let engine = read_src("chartdx/engine/controls.rs");
    let follow = code_only(braced_body(&engine, "pub fn set_follow("));
    assert!(
        follow.contains("if self.data.borrow().historical || self.follow == follow {"),
        "set_follow must return before the live-reset body when the engine is historical"
    );
    let panel = read_src("panels/chart/construct.rs");
    let historical = code_only(braced_body(&panel, "pub fn new_historical("));
    assert!(
        historical.contains("panel.chart.set_historical(true);"),
        "new_historical must tell its engine that the panel shows a closed interval"
    );
    let set_hist = code_only(braced_body(&engine, "pub fn set_historical("));
    assert!(
        set_hist.contains("set_manual_persistent()"),
        "set_historical must freeze the pane off the live edge before the trade is framed"
    );
}

/// A trade window must restore its shared Y-scale and persist a pick into layout.
///
/// One remembered value for every trade window, same policy as geometry. Auto (`None`) remains
/// the default when nothing was saved. Reverting this to a ban on `force_scale` / `layout` would
/// reopen every trade on Auto and drop the user's zoom across restart.
#[test]
fn trade_windows_restore_and_persist_the_shared_scale() {
    let window = code_only(&read_src("trade_window/window.rs"));
    assert!(
        window.contains("trade_window_scale"),
        "opening a trade window must read the shared remembered scale"
    );
    assert!(
        window.contains("force_scale("),
        "opening a trade window must re-apply a saved scale onto the new panel"
    );
    let view = code_only(&read_src("trade_window/mod.rs"));
    let pick = braced_body(&view, "pub(crate) fn pick_scale(");
    assert!(
        pick.contains("trade_window_scale"),
        "picking a scale must write the shared layout field"
    );
    assert!(
        pick.contains("layout_dirty"),
        "picking a scale must mark the layout dirty so it reaches layout.toml"
    );
    // #608: the Scale hotkey must reuse the same persist/force path as the header dropdown, never
    // call `force_scale`/`set_scale` directly — otherwise the key and the dropdown disagree, the
    // step forgets itself on reopen, and a manual drag at the end of the preset list stops being
    // dropped the way `pick_scale` already guarantees.
    let hotkeys = code_only(&read_src("trade_window/hotkeys.rs"));
    let dispatch_hotkey = braced_body(&hotkeys, "fn dispatch_hotkey(");
    assert!(
        dispatch_hotkey.contains("crate::controls::step_scale(")
            && dispatch_hotkey.contains("self.pick_scale("),
        "the scale hotkey must step through controls::step_scale and persist through pick_scale"
    );
    assert!(
        !dispatch_hotkey.contains("force_scale(") && !dispatch_hotkey.contains("set_scale("),
        "the scale hotkey must not bypass pick_scale's persist/force path"
    );
}

/// `report_trades.rs:ChartPanel::load_history_scope` must only publish loaded markers after a
/// Report coin click; a viewport action would move or rescale the reader's chart unrequested.
#[test]
fn report_coin_history_load_does_not_change_the_viewport() {
    let source = code_only(&read_src("panels/chart/report_trades.rs"));
    let load_history = braced_body(&source, "fn load_history_scope(");
    let successful_load = braced_body(load_history, "Ok((history, exits)) => {");
    assert!(
        successful_load.contains("this.publish_trade_history("),
        "a successful non-empty history read must publish the loaded markers"
    );
    for forbidden in [
        "this.chart.show_time_range(",
        "this.chart.center_time_range(",
        "this.mark_input_changed(cx);",
    ] {
        assert!(
            !successful_load.contains(forbidden),
            "a Report coin click must not change the viewport through `{forbidden}`"
        );
    }
}

/// `labels_popup/mod.rs:name_budget` must subtract UI-scaled control-tier button padding, not
/// Font-scaled padding: replacing the tier's `pad_x` with `design::font_w` makes
/// a raised UI delta overflow the chart-label name button while Font remains at its default.
#[test]
fn chart_label_name_budget_uses_the_button_s_ui_scale() {
    let source = code_only(&read_src("chart_tabs/labels_popup/mod.rs"));
    let budget = braced_body(&source, "pub(super) fn name_budget(");
    assert!(
        budget.contains("design::CONTROL_TIER.control_metrics().pad_x"),
        "name_budget must subtract MoonButton padding with the UI scale"
    );
}

/// Every hit test in the chart reads the engine's own `chartdx::pane_layout` instead of deriving a
/// second copy of the split. `local_pane_areas` answers where a click lands; `plot_metrics_for`
/// feeds wheel zoom, drag pan and snap-to-live; `try_dblclick_to_main` decides where the
/// open-on-Main double click is refused. Each derived its own book width once, which is how they
/// came to work against a plot the engine does not draw — narrowed on a cramped pane, absent when
/// the book is off, and on a book-only broom pane floored at a single pixel while the book covers
/// everything.
#[test]
fn chart_hit_testing_reads_the_engines_own_pane_layout() {
    const READERS: &[(&str, &str)] = &[
        ("panels/chart/geom.rs", "fn local_pane_areas("),
        ("chartdx/input.rs", "fn areas_of("),
        ("chartdx/input.rs", "fn plot_metrics_for("),
        ("chartdx/input.rs", "fn try_dblclick_to_main("),
    ];
    for (file, signature) in READERS {
        let source = code_only(&read_src(file));
        let body = braced_body(&source, signature);
        assert!(
            !body.contains("GLASS_ZONE_PX"),
            "{file}:{signature} must not derive an order-book width of its own"
        );
    }
    for (file, signature) in READERS {
        let source = code_only(&read_src(file));
        let body = braced_body(&source, signature);
        assert!(
            body.contains("pane_layout(") || body.contains("areas_of("),
            "{file}:{signature} must take its geometry from the shared layout"
        );
    }
}

/// Chart-tab Enter subscriptions must defer the common opening funnel until their host borrow
/// ends.
///
/// Breakage this pins: removing `window.defer` from `chart_tabs/common.rs::coin_enter_handler`.
/// Enter would update the borrowed host and panic instead of opening the selected market.
#[test]
fn enter_subscriptions_defer_the_common_coin_opening_funnel() {
    for path in ["chart_tabs/mod.rs", "chart_tabs/detached_host/mod.rs"] {
        let source = code_only(&read_src(path));
        assert!(
            source.contains("CoinSearch::new(window, cx)"),
            "{path} must use the shared coin field"
        );
    }

    let common = code_only(&read_src("chart_tabs/common.rs"));
    assert!(
        common.contains("MoonInputEvent::PressEnter") && common.contains("coin_enter_handler(")
    );
    let handler = braced_body(
        &common,
        "pub(super) fn coin_enter_handler<T: CoinPopupHost>(",
    );
    assert!(
        handler.contains("coin_pick_handler(") && handler.contains("window.defer("),
        "coin_enter_handler must defer coin_pick_handler until the subscription releases its host borrow"
    );
}

/// An empty chart stack must retain its muted localized hint inside the size-probed render path.
///
/// Breakage this pins: removing the empty-state hint or its size probe while restyling Main. A
/// newly opened workspace would render a blank, unmeasured chart area.
///
/// The screen itself is built in `main_stack/empty.rs`, which also owns what the ⚙ there switches
/// on; the stack keeps the branch and the probe. Both halves are asserted, so moving the hint out
/// of the module or the probe out of the branch each still fails here.
#[test]
fn empty_chart_stack_keeps_its_localized_size_probed_hint() {
    let screen = read_src("chart_tabs/main_stack/empty.rs");
    let empty = braced_body(&screen, "pub(super) fn empty_screen(");
    assert!(
        empty.contains("chart.empty.hint") && empty.contains("text_muted"),
        "the empty Main screen must show chart.empty.hint in muted text"
    );

    let main_stack = read_src("chart_tabs/main_stack/render.rs");
    let render = braced_body(
        &main_stack,
        "fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement",
    );
    let branch = braced_body(render, "if self.charts.is_empty() {");
    assert!(
        branch.contains("empty::empty_screen("),
        "the empty Main stack branch must render the empty screen"
    );
    assert!(
        branch.contains("with_size_probe("),
        "the empty Main stack must remain inside the size-probed render path"
    );

    // The statistics view owns a live feed, so it must be reconciled BEFORE the branch: asked
    // about only on the empty screen, a chart opening would never reach the question and the feed
    // would outlive the screen it belongs to. That is the defect this ordering fixed.
    let sync = render
        .find("sync_crowd_stats(")
        .expect("Main render must reconcile the crowd statistics view");
    let branches = render
        .find("if self.charts.is_empty() {")
        .expect("Main render must branch on an empty stack");
    assert!(
        sync < branches,
        "the crowd statistics view must be reconciled before the empty/non-empty branch, or a          chart opening never reaches it and the view goes on drawing under the chart"
    );

    for key in ["chart.coin.cores", "chart.empty.hint"] {
        assert_locale_key_in_every_language("shell", key);
    }
}

/// Coin-search rendering must resolve its narrowed bucket before rendering, never post-filter a
/// wide result set by core.
///
/// Breakage this pins: adding `cores_for` or `retain(|hit| hit.core` after a wide cache lookup.
/// The suggestion cache would keep serving the previous core's markets for its full lifetime.
#[test]
fn coin_search_never_post_filters_a_wide_result_set() {
    let coin_search = read_unsplit("controls/coin_search.rs");
    let popup = code_only(braced_body(
        &coin_search,
        "pub(crate) fn render_popup<F, G, H, E>(",
    ));
    let rows = code_only(braced_body(&coin_search, "fn push_section<F, G, E>("));
    for (name, body) in [("render_popup", popup), ("push_section", rows)] {
        assert!(
            !body.contains("cores_for(") && !body.contains(".retain(|hit| hit.core"),
            "{name} must receive a narrowed bucket result, never post-filter a wide cached result"
        );
    }
}

/// A strategy-only update must pass both frame and pane gates and use that pane's core snapshot.
#[test]
fn strategy_colors_wake_both_order_geometry_cache_gates() {
    let state = code_only(&read_src("chartdx/data_state/state.rs"));
    let signature = braced_body(&state, "fn order_signature(");
    let panes = braced_body(signature, "for ix in 0..container.pane_count()");
    assert!(panes.contains("container.target_ref(ix)"));
    assert!(panes.contains("core_st.strategies_rev"));
    assert!(panes.contains("core_st.schema_rev"));
    let orders = code_only(&read_src("chartdx/data_state/orders.rs"));
    assert!(orders.contains("pr.last_order_strategies_rev != core_st.strategies_rev"));
    assert!(orders.contains("pr.last_order_strategies_rev = core_st.strategies_rev"));
    assert!(orders.contains("pr.last_order_schema_rev != core_st.schema_rev"));
    assert!(orders.contains("pr.last_order_schema_rev = core_st.schema_rev"));
    let live_geometry = orders
        .split_once("moon_chart::build_order_geometry(")
        .and_then(|(_, tail)| tail.split_once(");"))
        .map(|(call, _)| call)
        .expect("live order geometry pass");
    assert!(live_geometry.contains("&core_st.strategies,"));
    assert!(live_geometry.contains("core_st.schema.as_ref(),"));
}

/// The bought/sold switch (`candle_volume_sides`, `VolumeStyle.m3.x`) splits the bottom band in
/// two halves on every backend: from the split boundary (`m3.y`) on, the sides layer draws the
/// rolling sums and the candle band culls itself; before it, the candle band continues on the
/// SAME linear scale — its turnover read as an interval figure (`m3.z`), in its own up/down
/// colours — with no `sqrt` anywhere, because the shared labels read `max` and `max / 2`.
/// One scale bracket: the sides layer's; the candle band has none of its own, since the band is
/// one switch and the split is on whenever it draws. And the sides layer draws AFTER the
/// candles, covering the candle bucket that straddles the boundary.
#[test]
fn every_backend_splits_the_band_at_the_sides_boundary() {
    const CANDLE_BAND: &[(&str, &str, &str, &str)] = &[
        (
            "chartdx/shaders/candles.hlsl",
            "cd.t_open >= vs_m3.y",
            "vs_m3.z / max(tf_rel, 1.0)",
            "vs_m3.x >= 0.5",
        ),
        (
            "chartdx/shaders/native_candles.wgsl",
            "cd.t_open >= vs.m3.y",
            "vs.m3.z / max(tf_rel, 1.0)",
            "vs.m3.x >= 0.5",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "cd.t_open >= vs.m3.y",
            "vs.m3.z / max(tf_rel, 1.0)",
            "vs.m3.x >= 0.5",
        ),
    ];
    for (path, boundary_cull, interval_read, switch_gate) in CANDLE_BAND {
        let source = code_only(&read_src(path));
        let body = braced_body(&source, "volume_bars_vertex(");
        assert!(
            body.contains(boundary_cull),
            "{path}: the candle band must cull itself past the split boundary (`{boundary_cull}`)"
        );
        let height = braced_body(&source, "vol_height_px(");
        assert!(
            height.contains(interval_read) && !height.contains("sqrt"),
            "{path}: the candle turnover must be read as an interval figure on the linear scale"
        );
        assert!(
            !source.contains("volume_scale_vertex("),
            "{path}: the candle band has no scale of its own; the sides layer draws the bracket"
        );
        let body = braced_body(&source, "volume_bars_vertex(");
        assert!(
            body.contains(switch_gate),
            "{path}: the boundary cull is gated on the switch (`{switch_gate}`)"
        );
        let fragment = braced_body(&source, "volume_bars_fragment(");
        assert!(
            !fragment.contains("neutral"),
            "{path}: the candle half keeps its up/down colours with the switch on"
        );
    }

    const SIDES_BAND: &[(&str, &str, &str)] = &[
        (
            "chartdx/shaders/side_volume.hlsl",
            "vs_m3.x < 0.5",
            "vs_m3.x >= 1.5",
        ),
        (
            "chartdx/shaders/native_side_volume.wgsl",
            "vs.m3.x < 0.5",
            "vs.m3.x >= 1.5",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "vs.m3.x < 0.5",
            "vs.m3.x >= 1.5",
        ),
    ];
    for (path, own_gate, stacked_gate) in SIDES_BAND {
        let source = code_only(&read_src(path));
        let body = braced_body(&source, "side_band_vertex(");
        assert!(
            body.contains(own_gate),
            "{path}: the sides layer must draw only with the switch on (`{own_gate}`)"
        );
        assert!(
            body.contains(stacked_gate),
            "{path}: the stacked kind must lift the sell column (`{stacked_gate}`)"
        );
        assert!(
            !body.contains("sqrt"),
            "{path}: the sides half is linear; a square root breaks its `max / 2` label"
        );
        let scale = braced_body(&source, "side_scale_vertex(");
        assert!(
            scale.contains(own_gate) && !scale.contains("sqrt"),
            "{path}: the sides scale lines are linear and gated on the switch"
        );
    }

    const DRAWS: &[(&str, &str, &str)] = &[
        (
            "chartdx/backend.rs",
            "self.candles.render(view, context, rtv, gpu, panel_clip);",
            "self.side_volume.render(view, context, rtv, gpu, panel_clip);",
        ),
        (
            "chartdx/wgpu_backend/render.rs",
            "&pipelines.candles",
            "&pipelines.side_volume",
        ),
        (
            "chartdx/metal_backend.rs",
            "&pipelines.candles",
            "&pipelines.side_volume",
        ),
    ];
    for (path, candle_draw, side_draw) in DRAWS {
        let source = code_only(&read_src(path));
        let candle_at = source
            .find(candle_draw)
            .unwrap_or_else(|| panic!("{path}: missing candle draw"));
        let side_at = source
            .find(side_draw)
            .unwrap_or_else(|| panic!("{path}: missing sides band draw"));
        assert!(
            candle_at < side_at,
            "{path}: the sides half must draw after the candles to cover the boundary bucket"
        );
    }
}

/// The band's scale is Moonbot's BRACKET — a stem and three ticks — built by one function per
/// shader file and drawn with `moon_chart::volume_bars::VOLUME_SCALE_INSTANCES` quads on every
/// backend, so the instance count and the vertex geometry cannot disagree. Its x comes from the
/// uniform's signed inset, the rule the text pass places the labels from. And the band is ONE
/// switch: `market.rs` reads the two stored fields through `volume_band_on`, never one of them
/// alone — a stored pair an older build wrote (the split over an OFF style, bars, hills without
/// the split) would otherwise draw a half-state the popup's checkbox cannot show.
#[test]
fn the_volume_scale_is_one_bracket_drawn_by_the_sides_layer() {
    const SHADERS: &[(&str, &[&str])] = &[
        ("chartdx/shaders/side_volume.hlsl", &["side_scale_vertex("]),
        (
            "chartdx/shaders/native_side_volume.wgsl",
            &["side_scale_vertex("],
        ),
        (
            "chartdx/shaders/chart_native.metal",
            &["side_scale_vertex("],
        ),
    ];
    for (path, entries) in SHADERS {
        let source = code_only(&read_src(path));
        let helper = braced_body(&source, "scale_bracket_quad(");
        assert!(
            helper.contains("iid == 0u") && helper.contains("iid == 2u"),
            "{path}: the bracket helper must build the stem (instance 0) and the ticks by instance"
        );
        assert!(
            helper.contains("clamp(off, 0.0, cv_bounds.z)")
                || helper.contains("clamp(off, 0.0, cv.bounds.z)"),
            "{path}: the stem's inset must be clamped into the plot, as the text pass clamps it"
        );
        for entry in *entries {
            let body = braced_body(&source, entry);
            assert!(
                body.contains("scale_bracket_quad("),
                "{path}: `{entry}` must draw the shared bracket rather than lines of its own"
            );
            assert!(
                !body.contains("cv_bounds.z, th") && !body.contains("cv.bounds.z, th"),
                "{path}: `{entry}` must not draw a full-width line any more"
            );
        }
    }

    for path in [
        "chartdx/side_volume.rs",
        "chartdx/wgpu_backend/render.rs",
        "chartdx/metal_backend.rs",
    ] {
        let source = code_only(&read_src(path));
        assert!(
            source.contains("moon_chart::volume_bars::VOLUME_SCALE_INSTANCES"),
            "{path}: the scale draw must take its instance count from moon_chart"
        );
    }

    let market = code_only(&read_src("chartdx/data_state/market.rs"));
    assert!(
        market.contains("let sides_on = moon_chart::volume_bars::volume_band_on("),
        "market.rs: the band switch must be read through the one rule, not one stored field"
    );
    assert!(
        !market.contains("let sides_on = self.chart_graphics.candle_volume_sides;"),
        "market.rs: reading the split field alone is a half-state of the one switch"
    );
    assert!(
        market.contains("moon_chart::volume_bars::scale_bracket_signed_inset("),
        "market.rs: the bracket's inset must reach the uniform from the shared rule"
    );
    let prepare = code_only(&read_src("chartdx/text/prepare.rs"));
    assert!(
        prepare.contains("moon_chart::volume_bars::scale_bracket_offset("),
        "prepare.rs: the labels must place from the shared bracket rule"
    );
}

/// The horizontal volumes (Moonbot's `HVol`) are one layer on every backend: a zone-gated row
/// pass drawn the way the bottom band's sides layer draws its columns — the bought length, then
/// the sold one over it, the stacked kind continuing the sold length from where the bought one
/// ends — plus a backdrop pass drawn with the shared instance count, and both drawn in the base
/// pass after the order zones and BEFORE the candles: laid over the plot (`hvol_overlay`) the
/// rows must sit under the bodies and the crosses like the bottom band, and carved out beside it
/// nothing else draws in their zone, so one order serves both. The zone's width comes from the
/// one pane layout every hit test reads, so a click on the zone can never pan a plot that was
/// drawn narrower.
#[test]
fn every_backend_draws_the_horizontal_volumes_the_same_way() {
    const SHADERS: &[(&str, &str, &str)] = &[
        (
            "chartdx/shaders/hvol.hlsl",
            "hs_zone.z < 1.0",
            "hs_m.y >= 0.5",
        ),
        (
            "chartdx/shaders/native_hvol.wgsl",
            "hs.zone.z < 1.0",
            "hs.m.y >= 0.5",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "hs.zone.z < 1.0",
            "hs.m.y >= 0.5",
        ),
    ];
    for (path, zone_gate, stacked_gate) in SHADERS {
        let source = code_only(&read_src(path));
        let rows = braced_body(&source, "hvol_row_vertex(");
        assert!(
            rows.contains(zone_gate),
            "{path}: the rows must draw only with a zone (`{zone_gate}`)"
        );
        assert!(
            rows.contains(stacked_gate),
            "{path}: the stacked kind must be the switch (`{stacked_gate}`)"
        );
        assert!(
            rows.contains("vid >= 6u"),
            "{path}: the sold length is the second six vertices, over the bought one"
        );
        assert!(
            !rows.contains("sqrt"),
            "{path}: row length is linear; a square root breaks the max label"
        );
        let bg = braced_body(&source, "hvol_bg_vertex(");
        assert!(
            bg.contains(zone_gate) && bg.contains("iid == 4u"),
            "{path}: the backdrop pass draws the fill and four border edges, zone-gated"
        );
    }

    const DRAWS: &[(&str, &str, &str, &str)] = &[
        (
            "chartdx/backend.rs",
            "self.userdata.render_zones(view, context, rtv, gpu);",
            "self.hvol.render(view, context, rtv, gpu, panel_clip);",
            "self.candles.render(view, context, rtv, gpu, panel_clip);",
        ),
        (
            "chartdx/wgpu_backend/render.rs",
            "&pipelines.zone,",
            "&pipelines.hvol_rows",
            "&pipelines.candles,",
        ),
        (
            "chartdx/metal_backend.rs",
            "&pipelines.zone,",
            "&pipelines.hvol_rows",
            "&pipelines.candles,",
        ),
    ];
    for (path, before, hvol_draw, after) in DRAWS {
        let source = code_only(&read_src(path));
        let before_at = source
            .find(before)
            .unwrap_or_else(|| panic!("{path}: missing the order-zones draw"));
        let hvol_at = source
            .find(hvol_draw)
            .unwrap_or_else(|| panic!("{path}: missing the horizontal volumes draw"));
        let after_at = source
            .find(after)
            .unwrap_or_else(|| panic!("{path}: missing the candles draw"));
        assert!(
            before_at < hvol_at && hvol_at < after_at,
            "{path}: the horizontal volumes draw after the order zones and before the candles"
        );
    }
    for path in [
        "chartdx/hvol.rs",
        "chartdx/wgpu_backend/render.rs",
        "chartdx/metal_backend.rs",
    ] {
        let source = code_only(&read_src(path));
        assert!(
            source.contains("HVOL_BG_INSTANCES"),
            "{path}: the backdrop draw must take its instance count from the shared constant"
        );
    }

    // One style struct on the Rust side and three shader-side mirrors: the same number of
    // 16-byte members in each, or an upload lands a field in the wrong slot with no compiler to
    // say so. Counted rather than named, so a renamed member still passes and a dropped one fails.
    let rust = code_only(&read_src("chartdx/types.rs"));
    let rust_body = braced_body(&rust, "pub struct HvolStyleGpu ");
    let rust_members = rust_body.matches("[f32; 4]").count();
    assert_eq!(
        rust_members, 6,
        "chartdx/types.rs: HvolStyleGpu is six vec4s"
    );
    for (path, header, member) in [
        ("chartdx/shaders/hvol.hlsl", "cbuffer HvolStyle ", "float4 "),
        (
            "chartdx/shaders/native_hvol.wgsl",
            "struct HvolStyle ",
            "vec4<f32>",
        ),
        (
            "chartdx/shaders/chart_native.metal",
            "struct HvolStyle ",
            "float4 ",
        ),
    ] {
        let source = code_only(&read_src(path));
        let body = braced_body(&source, header);
        assert_eq!(
            body.matches(member).count(),
            rust_members,
            "{path}: HvolStyle must carry as many members as HvolStyleGpu"
        );
    }

    // The zone is part of the one layout, and every reader passes the tab's own spec into it.
    let layout = code_only(&read_src("chartdx/pane_layout.rs"));
    let body = braced_body(&layout, "fn pane_layout(");
    assert!(
        body.contains("hvol_carved_w") && body.contains("ZONE_MIN_PX"),
        "chartdx/pane_layout.rs: pane_layout must carve the zone and floor it at ZONE_MIN_PX"
    );
    // Laid over the plot, the zone is floored AFTER it is clamped to the plot: the pane-relative
    // width can pass the floor while the strip a cramped plot leaves for it cannot.
    assert!(
        body.contains("w.min(chart_w)") && body.contains("hvol_floor"),
        "chartdx/pane_layout.rs: the overlaid zone must be clamped to the plot and floored after that"
    );
    for (file, signature) in [
        ("chartdx/data_state/market.rs", "pane_layout("),
        ("chartdx/input.rs", "fn areas_of("),
        ("panels/chart/geom.rs", "fn local_pane_areas("),
    ] {
        let source = code_only(&read_src(file));
        let at = source
            .find(signature)
            .unwrap_or_else(|| panic!("{file}: missing `{signature}`"));
        let window = &source[at..source.len().min(at + 600)];
        assert!(
            window.contains("zone_spec(") || window.contains("self.hvol"),
            "{file}: `{signature}` must hand the layout the tab's horizontal-volume zone"
        );
    }
}

/// Issue #647 F5: `corner_strip_h` must follow the one pinnability rule, never be hard-wired to
/// `CHART_CORNER_STRIP_H` (every button-less Main pane loses 18 px for nothing) or to `0.0`
/// (the bug ships unfixed).
#[test]
fn corner_button_reservation_follows_the_one_pin_rule() {
    let market = code_only(&read_src("chartdx/data_state/market.rs"));
    assert!(market.contains("pr.corner_buttons =") && market.contains("is_pinnable("));
    let prepare = code_only(&read_src("chartdx/text/prepare.rs"));
    assert!(prepare.contains("corner_strip_h:") && prepare.contains("CHART_CORNER_STRIP_H"));
}

/// Lock/pin/broom each need a STATE-dependent tooltip, or the anchor-vs-follower defect this
/// issue was filed for returns on whichever button lost its second key.
#[test]
fn chart_strip_buttons_carry_state_dependent_tooltips() {
    let source = code_only(&read_src("panels/chart/render.rs"));
    let cases = [
        (
            "chart-lock-{idx}",
            ["chart.strip.lock_anchor_tip", "chart.strip.lock_tip"],
        ),
        (
            "chart-pin-{idx}",
            ["chart.strip.pin_tip", "chart.strip.unpin_tip"],
        ),
        (
            "chart-broom-{idx}",
            ["chart.strip.broom_tip", "chart.strip.broom_on_tip"],
        ),
    ];
    for (id, tips) in cases {
        let anchor = format!("format!(\"{id}\")");
        let chain = chain_between(&source, &anchor, ".on_click(", "tooltip chain");
        assert!(chain.contains(".tooltip("), "{id}: missing .tooltip(");
        for tip in tips {
            assert!(chain.contains(tip), "{id}: missing {tip}");
        }
    }
}

/// The engine must learn `compare_eligible` every render, or captions silently stop clearing the
/// lock with no compile error and no other test red.
#[test]
fn chart_panel_pushes_compare_lock_shown_every_render() {
    let source = code_only(&read_src("panels/chart/render.rs"));
    let render = braced_body(
        &source,
        "fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement",
    );
    assert!(render.contains("set_compare_lock_shown(self.compare_eligible)"));
}

/// The button geometry and the caption reservation must share one set of design tokens, or a
/// resized button reopens the overlap while every other test stays green.
#[test]
fn chart_strip_button_geometry_matches_the_caption_reservation() {
    let design = read_unsplit("design.rs");
    assert_eq!(parse_f32_const(&design, "CHART_CORNER_BTN_TOP"), Some(3.0));
    assert_eq!(
        parse_f32_const(&design, "CHART_CORNER_BTN_SIZE"),
        Some(15.0)
    );
    let source = code_only(&read_src("panels/chart/render.rs"));
    for id in ["chart-pin-{idx}", "chart-lock-{idx}", "chart-broom-{idx}"] {
        let anchor = format!("format!(\"{id}\")");
        let chain = chain_between(&source, &anchor, ".on_click(", "bounds chain");
        assert!(
            chain.contains("CHART_CORNER_BTN_TOP") && chain.contains("CHART_CORNER_BTN_SIZE"),
            "{id}: bounds literal drifted from the design tokens the captions reserve against"
        );
    }
}

/// Issue #647's six tooltip keys must ship in every language, or that locale shows the raw key.
#[test]
fn chart_strip_tooltip_keys_ship_in_three_languages() {
    for key in [
        "chart.strip.pin_tip",
        "chart.strip.unpin_tip",
        "chart.strip.lock_tip",
        "chart.strip.lock_anchor_tip",
        "chart.strip.broom_tip",
        "chart.strip.broom_on_tip",
    ] {
        assert_locale_key_in_every_language("shell", key);
    }
}

/// Issue #675: while Sells-to-zone is armed, the cursor badge must read as a MODE — its own
/// accent and its own draw helper — and stay below-right of the crosshair, outside the
/// crosshair-label switch.
///
/// Breakage: routing it through `draw_label_text(..., readout)` again paints one small grey
/// glyph in the readout cluster, which is the failure the issue reported.
#[test]
fn sells_zone_cursor_badge_does_not_inherit_the_readout_style() {
    let prepare = read_src("chartdx/text/prepare.rs");
    let start = prepare
        .find("Sells-to-zone mode marker")
        .expect("prepare.rs must still host the Sells-to-zone cursor badge");
    let rest = &prepare[start..];
    let end = rest
        .find("A per-tab \"crosshair label\"")
        .expect("the badge must sit before the crosshair-label switch");
    let block = &rest[..end];
    assert!(
        block.contains("self.draw_cursor_badge_text(")
            && block.contains("self.measure_cursor_badge_text("),
        "the badge must use its own draw/measure helpers, not the readout ones"
    );
    assert!(
        block.contains("self.ui_palette.accent"),
        "the badge must take the live palette accent, not readout_label"
    );
    assert!(
        !block.contains("draw_label_text") && !block.contains(", readout)"),
        "the badge must not inherit draw_label_text(..., readout)"
    );
    assert!(
        block.contains("CURSOR_BADGE_DX") && block.contains("CURSOR_BADGE_DY"),
        "placement stays below-right of the crosshair"
    );
    assert!(
        prepare.contains("Deliberately NOT behind the crosshair-label switch"),
        "the badge must keep surviving the crosshair-label switch"
    );
    let engine = code_only(&read_src("chartdx/engine/geometry.rs"));
    let upload = braced_body(&engine, "pub fn set_ui_palette(");
    assert!(
        upload.contains("ui_palette.accent"),
        "set_ui_palette must watch accent so a theme swap still reaches the badge"
    );
    let size = code_only(braced_body(
        &read_src("chartdx/text/mod.rs"),
        "fn cursor_badge_font_px(",
    ));
    assert!(
        size.contains("BODY_TEXT") && size.contains("CURSOR_BADGE_TIER_STEP"),
        "badge size must go through the control-tier body plus the t_body_lg step"
    );
}

/// A camera-only change (wheel, pan) must run the UNFORCED order sync, and that sync must be able
/// to see the trade arrows' built span. `panels/chart/render.rs` reverting its camera branch to
/// `sync_orders_if_visible(cx, true)` rebuilds every overlay on every wheel tick again; dropping
/// `trade_history_sig(` from `ChartDataState::order_signature` lets an unforced sync sleep through
/// a pan past the built span, so the arrows are never re-culled; an unconditional
/// `dirty_all_trade_panes` ahead of the patch in `set_trade_hover` turns every hover into a
/// full rebuild of every pane.
#[test]
fn camera_moves_take_the_unforced_sync_that_the_trade_span_can_wake() {
    let render = code_only(&read_src("panels/chart/render.rs"));
    let camera = render
        .split_once("} else if self.camera_dirty {")
        .expect("render.rs must keep a camera-only branch")
        .1;
    let camera = &camera[..camera.find('}').expect("camera branch closes")];
    assert!(
        camera.contains("self.sync_orders_if_visible(cx, false);"),
        "the camera branch must run the unforced sync: {camera}"
    );
    assert!(!camera.contains("sync_orders_if_visible(cx, true)"));

    let state = code_only(&read_src("chartdx/data_state/state.rs"));
    let sig = braced_body(&state, "pub(crate) fn order_signature(");
    assert!(
        sig.contains("trade_history_sig("),
        "order_signature must fold in each pane's trade_history_sig"
    );

    let sync = code_only(&read_src("chartdx/trade_history_sync.rs"));
    let hover = braced_body(&sync, "pub(super) fn set_trade_hover(");
    let patch_at = hover
        .find("self.patch_trade_hover(")
        .expect("set_trade_hover must try the in-place patch");
    let head = &hover[..patch_at];
    // The only rebuild allowed ahead of the patch is the backend that cannot patch at all.
    let guarded = braced_body(
        head,
        "if !super::backend::PlatformLayers::can_patch_markers()",
    );
    let unguarded = head.replacen(guarded, "", 1);
    assert!(
        !unguarded.contains("dirty_all_trade_panes("),
        "set_trade_hover dirties every pane before trying the patch: {unguarded}"
    );
}
