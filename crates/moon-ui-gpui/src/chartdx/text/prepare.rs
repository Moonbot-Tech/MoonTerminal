//! Main `prepare_text` implementation for axes, order-line labels, and cursor readouts.

use moon_chart::axes::format_price;
use moon_chart::figures::LabelValue as FigLabelValue;
use moon_chart::order_geometry::PlotEdge;
use moon_core::figures::LabelPlace as FigLabelPlace;
use rust_i18n::t;

use super::*;

/// The price label's existing inset from the plot or pane edge.
const PRICE_AXIS_PAD_X: f32 = 4.0;

impl RenderState {
    /// Measure the private part separately only when a picture needs to preserve the public tag.
    pub(super) fn draw_order_label(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
        pane: usize,
        source: usize,
        x: f32,
        y: f32,
        fg: Hsla,
    ) -> anyhow::Result<PlacedLabel> {
        let label = &self.panes[pane].order_labels[source];
        let masked = self
            .report_text
            .recording()
            .then(|| report::order_text(&label.text, label.priority, label.age.is_some()));
        let painted = masked.as_deref().unwrap_or(&label.text);
        let m = draw_label_text_run(
            &mut self.text_runs,
            &mut self.text_run_cursor,
            ctx,
            self.label_font_delta,
            painted,
            x,
            y,
            1.,
            0.,
            fg,
        )?;
        let placement = PlacedLabel {
            x,
            y,
            ax: 1.,
            ay: 0.,
            w: m.width.as_f32(),
            h: m.line_height.as_f32(),
            solid: false,
        };
        if !self.report_text.recording() {
            return Ok(placement);
        }
        let cover = report::order(label.priority, label.age.is_some());
        // The entry formatter emits a bare tag, an amount with a tag, or just an amount.
        // A position age has its own field and is public, including its tag.
        if label.priority == PRIO_BUY
            && cover.is_some()
            && let Some(tag) = label.text.find('[')
        {
            let amount = label.text[..tag].trim_end();
            let left = placement.x - placement.w;
            if !amount.is_empty() {
                let width = measure_label_text_run(
                    &mut self.text_runs,
                    self.text_run_cursor,
                    ctx,
                    self.label_font_delta,
                    painted[..painted.find('[').expect("preserved buy tag")].trim_end(),
                )
                .width
                .as_f32();
                self.text_run_cursor += 1;
                self.report_text
                    .record(ctx, amount, [left, y, width, placement.h], cover);
            }
            // The test oracle checks tag edges independently of the private amount.
            #[cfg(test)]
            {
                let tag = &label.text[tag..];
                let width = measure_label_text_run(
                    &mut self.text_runs,
                    self.text_run_cursor,
                    ctx,
                    self.label_font_delta,
                    tag,
                )
                .width
                .as_f32();
                self.text_run_cursor += 1;
                self.report_text
                    .record(ctx, tag, [x - width, y, width, placement.h], None);
            }
        } else {
            self.report_text.label(ctx, &label.text, &placement, cover);
        }
        Ok(placement)
    }

    /// Prepares axis, order, cursor, and corner-caption text runs for the current frame.
    ///
    /// This is also the sole owner of the caption's backing-plate geometry: publishing the finished
    /// rectangle with the measured runs keeps the later readout pass from repeating layout rules.
    ///
    /// Args:
    ///     ctx: Text context used to measure and retain GPU text runs.
    ///
    /// Returns:
    ///     The widest measured price-axis label including its side padding, or none when hidden.
    ///
    /// Errors:
    ///     Propagates failures from measuring or drawing retained text runs.
    pub(crate) fn prepare_text(
        &mut self,
        ctx: &mut GpuCanvasTextContext<'_>,
    ) -> anyhow::Result<Option<f32>> {
        self.caption_fit_memo.begin_pass(
            crate::design::mono().as_ref(),
            ctx.scale_factor(),
            ctx.content_zoom(),
        );
        self.text_run_cursor = 0;
        // The text layer lays out in the chart's own logical pixels — the platform's, with the
        // window's content zoom taken out of the frame's factor — so its captions keep device
        // density under UI zoom like the rest of the chart. `content_px` crosses into GPUI's
        // content pixels at the draw and measure calls.
        let sf = (ctx.scale_factor() / ctx.content_zoom().max(0.1)).max(0.1);
        let ink = color(self.axis_label);
        let readout = color(self.readout_label);
        let label_neutral = color(self.label_neutral);
        // The caption foreground is independent of each module's backing plate.
        let caption_fg = color(self.caption_label);
        let mut firetest_text_drawn = false;
        let mut price_axis_width = 0.0_f32;
        // A shot is in flight. Read ONCE, outside the pane loop, so every pane in a multi-pane
        // chart makes the same choice within one frame.
        let shot_caption = self.shot_caption_active();
        // Held LOCAL until this pass succeeds. The fork appends the canvas text frame only when
        // `prepare_text` returns `Ok`, and there are fallible draws all the way down to this
        // function's own `Ok(())`. Committing the proof at the draw site would count a caption pass
        // that then errored and had its text frame discarded — precisely the blind capture the
        // proof exists to prevent.
        let mut shot_caption_drawn_now = false;

        for idx in 0..self.panes.len() {
            let (
                active,
                pane_bounds,
                view,
                epoch_ms,
                orderbook_enabled,
                price_axis_pos,
                time_axis_visible,
            ) = {
                let pr = &self.panes[idx];
                (
                    pr.active,
                    pr.pane_bounds,
                    pr.view,
                    pr.epoch_ms,
                    pr.orderbook_enabled,
                    pr.price_axis_pos,
                    pr.time_axis_visible,
                )
            };
            if !active {
                continue;
            }
            // Which aged order captions this pass draws is decided below, from scratch: a caption
            // drawn last frame and scrolled away since must stop waking the caption clock.
            if self.panes[idx].order_age_now_ms.is_some() {
                for label in &mut self.panes[idx].order_labels {
                    label.age_drawn = false;
                }
            }
            let cached_last_price = self.panes[idx].cached_last_price;
            let prospective_usd = self.panes[idx].prospective_usd;
            // Read the band SEMANTICALLY. `volume_style.m` carries a reciprocal and a ratio,
            // both deliberately quantized for cache stability, so inverting them back into a
            // number to show the user would print a rounded lie.
            let volume_style = self.panes[idx].volume_style;
            let volume_stats = self.panes[idx].volume_stats;
            let volume_scale_right = self.panes[idx].volume_scale_right;
            let labels_over_volume = self.panes[idx].labels_over_volume;
            let mut placed = std::mem::take(&mut self.panes[idx].label_placed);
            placed.clear();
            let pane_left = pane_bounds[0] / sf;
            let pane_right = (pane_bounds[0] + pane_bounds[2]) / sf;
            let pane_bottom = (pane_bounds[1] + pane_bounds[3]) / sf;
            let plot_left = view.bounds[0] / sf;
            let plot_top = view.bounds[1] / sf;
            let plot_w = view.bounds[2] / sf;
            let plot_h = view.bounds[3] / sf;
            let plot_bottom = plot_top + plot_h;
            let plot_right = plot_left + plot_w;
            // Bottom-volume scale readout: the visible maximum against the band's top
            // reference line and the visible average against its own. Without them the two lines
            // say "some scale" rather than a quantity, and the band cannot be compared across
            // timeframes in this market. Quote-currency turnover gives the labels a monetary unit
            // rather than a base-unit count whose monetary meaning moves with price; markets with
            // different quote currencies remain separate scales.
            //
            // Band height mirrors the shader exactly, in logical units. `vol_band_h()` is the pane
            // height times the fraction and nothing else — the fixed pixel ceiling that once stood
            // beside it is gone, and reading the retired `m2.x` slot here would pin every label's
            // height to zero and silently stop drawing them. The same height lifts ChartBottom
            // captions above the bars, so the two cannot disagree about where the band ends.
            // The band is one switch: `m[0]` and `m3[0]` are set together by `market.rs`.
            let band_on = volume_style.m[0] >= 0.5;
            let volume_band_h = if band_on {
                (plot_h * volume_style.m[1]).max(0.0)
            } else {
                0.0
            };
            if band_on && let Some(stats) = volume_stats {
                let band = volume_band_h;
                // The band is LINEAR and its second line sits at the ratio itself, mirroring
                // the sides shader exactly.
                let avg_frac = volume_style.m[3].clamp(0.0, 1.0);
                // Moonbot's `Ind. Pos`: the scale is a bracket whose stem the shader stands
                // at the same offset this reads, and each label prints to the RIGHT of the
                // tick at its level — on either side, so the right-hand bracket's labels run
                // into the margin, exactly as the reference prints them.
                let bracket_x = plot_left
                    + moon_chart::volume_bars::scale_bracket_offset(plot_w, volume_scale_right);
                let label_x = bracket_x
                    + moon_chart::volume_bars::VOLUME_SCALE_TICK_PX
                    + moon_chart::volume_bars::VOLUME_SCALE_LABEL_GAP_PX;
                let label_ax = 0.0;
                for (frac, value) in [(1.0f32, stats.max), (avg_frac, stats.avg)] {
                    // Too close to the band floor to read: skip rather than overprint. The
                    // room a label needs follows its own line height, so the larger, bolder
                    // scale face cannot start hanging past the plot's bottom edge unnoticed.
                    if !super::volume_scale_label_fits(band, frac) {
                        continue;
                    }
                    // The room a label has is what lies between its tick and the plot's
                    // right edge — the right-hand bracket leaves it the margin only.
                    let Some(label) = super::volume_scale_label(
                        value,
                        &self.panes[idx].quote,
                        plot_right - label_x,
                        |text| {
                            super::measure_sized_text_run(
                                &mut self.text_runs,
                                self.text_run_cursor,
                                ctx,
                                text,
                                VOLUME_SCALE_FONT_SIZE,
                                VOLUME_SCALE_LINE_H,
                                VOLUME_SCALE_WEIGHT,
                            )
                            .width
                            .as_f32()
                        },
                    ) else {
                        continue;
                    };
                    let y = plot_bottom - band * frac;
                    self.draw_volume_scale_text(ctx, &label, label_x, y, label_ax, 0.5, ink)?;
                }
            }
            // Horizontal volumes: the zone's corner caption names the time window and the price
            // window it sums over — the reference prints `TimeFrame` and `PriceFrame` there, and it
            // is how a reader checks what `Auto` picked. The volume under the crosshair is printed
            // further down, with the cursor's other readouts.
            let hvol_zone = self.panes[idx].hvol_style.zone;
            // With plates (Moonbot's non-`transparent` side) the zone's captions print in the
            // readout ink on the dense readout plate — light on dark in every theme; without,
            // in the theme's plain caption ink over the rows.
            let hvol_plates = self.panes[idx].hvol_plates;
            let hvol_ink = if hvol_plates { readout } else { caption_fg };
            if hvol_zone[2] >= 1.0 {
                let zone_left = hvol_zone[0] / sf;
                let zone_top = hvol_zone[1] / sf;
                // Laid over the plot, the zone's top-left corner is the plot's, where the tab's
                // own corner captions print; the window caption drops to the zone's foot, above
                // the bottom band, instead of printing through them.
                let hvol_overlay = self.panes[idx].hvol_style.is_overlay();
                let zone_foot = (hvol_zone[1] + hvol_zone[3]) / sf - volume_band_h;
                if let Some((tf_s, pf_pct)) = self.panes[idx].hvol_caption {
                    let tf = match tf_s {
                        Some(s) => moon_chart::hvol::tf_label(s).unwrap_or_else(|| format!("{s}s")),
                        None => t!("chart.hvol.caption_max").to_string(),
                    };
                    let lines = [
                        t!("chart.hvol.caption_tf", tf = tf).to_string(),
                        t!("chart.hvol.caption_pf", pf = format!("{pf_pct:.2}")).to_string(),
                    ];
                    for (n, line) in lines.iter().enumerate() {
                        crate::diag::bump(&crate::diag::CHART_HVOL_CAPTION_DRAW);
                        let x = zone_left + HVOL_CAPTION_PAD;
                        let y = if hvol_overlay {
                            zone_foot - HVOL_CAPTION_PAD - LINE_H * (lines.len() - n) as f32
                        } else {
                            zone_top + HVOL_CAPTION_PAD + LINE_H * n as f32
                        };
                        let metrics = self.draw_text(ctx, line, x, y, 0.0, 0.0, hvol_ink)?;
                        if hvol_plates {
                            placed.push(PlacedLabel {
                                x,
                                y,
                                ax: 0.0,
                                ay: 0.0,
                                w: metrics.width.as_f32(),
                                h: metrics.line_height.as_f32(),
                                solid: true,
                            });
                        }
                    }
                }
            }
            // Price-axis side: Left places labels in the gutter left of the plot; Right places
            // them at the panel's right edge (the gutter beyond the order book); Hide omits the
            // axis. All variants anchor text by its right edge (alignment 1.0).
            use crate::persistence::chart_persist::PriceAxisPos;
            let axis_hidden = matches!(price_axis_pos, PriceAxisPos::Hide);
            let axis_on_right = matches!(price_axis_pos, PriceAxisPos::Right);
            let axis_label_x = if axis_on_right {
                pane_right - PRICE_AXIS_PAD_X
            } else {
                plot_left - PRICE_AXIS_PAD_X
            };

            // Configured captions. Everything about WHICH figures appear here, in what order and
            // in which corner, is the tab's label configuration; `text::captions` owns the layout
            // and publishes the backing plates. Drawn before the `plot_w` gate so a collapsed
            // book-only pane keeps its caption above the book, exactly as the fixed one did.
            let caption_input = crate::chartdx::text::CaptionGeomInput {
                pane_left,
                pane_right,
                plot_left,
                plot_right,
                plot_top,
                plot_bottom,
                orderbook_enabled,
                orderbook_left: self.panes[idx].orderbook_view.bounds[0] / sf,
                scale_factor: sf,
                // The band's own scale labels above keep the real height; only the captions are
                // told the band is not there, so they start at the plot's floor and print over
                // the bars.
                volume_band_h: if labels_over_volume {
                    0.0
                } else {
                    volume_band_h
                },
                corner_strip_h: if self.panes[idx].corner_buttons {
                    crate::design::CHART_CORNER_STRIP_H
                } else {
                    0.0
                },
            };
            self.draw_pane_captions(ctx, idx, caption_input, caption_fg)?;
            // Plates are published inside the caption pass. Plan cluster numbers after it so a
            // plate that appeared this frame hides the number on this frame, not the next one.
            self.draw_cluster_labels(ctx, idx, sf)?;
            // This pane's captions were drawn from labels the substitution had already reached.
            // `refresh_pane_labels` runs on the SYNC paths and on the countdown tick, not on this
            // one, so a presented frame can still carry captions built before the swap; the flag
            // is what tells those apart — and the countdown tick rebuilds it from the same
            // `shot_caption_active` this reads, so it cannot forge the proof. A
            // pane whose captions were suppressed for want of room draws no core name either, so
            // it does not hold the proof back.
            if shot_caption && self.panes[idx].labels_shot_substituted {
                shot_caption_drawn_now = true;
            }

            // Axes, cursor, and grid below apply only to a normal, non-collapsed chart.
            if plot_w < 60.0 || plot_h < 60.0 || view.price_to_px <= 0.0 {
                // The compare-mode ghost remains visible on a collapsed book-only broom chart:
                // derive volume/percentage from the book view, while the backend cursor layer
                // draws the line.
                self.draw_ghost_cursor_labels(ctx, idx, sf, &mut placed)?;
                self.layout_ladder_text(ctx, idx, sf, ladder::LadderPass::Draw(&placed))?;
                self.panes[idx].label_placed = placed;
                continue;
            }

            if !firetest_text_drawn {
                self.draw_firetest_text(ctx, plot_left, plot_top, plot_w, plot_h, ink)?;
                firetest_text_drawn = true;
            }

            let price_to_px = view.price_to_px / sf;
            let y_min = view.view_price0;
            let line_y = |price: f32| -> f32 {
                ((plot_bottom * sf) - (price - y_min) * view.price_to_px).round() / sf
            };
            let time_to_px = (view.time_to_px / sf).max(moon_chart::view::MIN_PX_PER_MS);
            let window_ms = plot_w as f64 / time_to_px as f64;
            let left_unix = epoch_ms + view.view_time0 as f64;

            // Order-line and cursor labels align their right edges to the order book's left edge,
            // or to the separate zone on the right. With the book enabled, the plot ends at the
            // book, so its right edge equals the book's left edge. Without the book, use the
            // control zone's left edge.
            let zone_left = if orderbook_enabled {
                plot_right
            } else {
                // Preserve the no-book text budget's existing logical-pixel convention.
                let zone_w = self.order_book_width_px.min((pane_right - pane_left) * 0.5);
                pane_right - zone_w
            };
            let label_x = zone_left - READOUT_PAD_X;

            // Order-line labels form a separate column left of the separator and align their
            // right edge to it. Resolve chart and book caption rows together before drawing,
            // so hidden captions produce neither text nor translucent backing plates.
            // Label row height follows the font size configured by the theme slider. Shared by
            // the order-label column and the figure readouts below it.
            let label_line_h = label_line_px(self.label_font_delta);
            if self.line_labels {
                // Where a label's line ends up, asked once and answered for both passes below —
                // the Y, whether it moved, and which edge it moved to are one question, and two
                // spellings of it are how a caption ends up on an edge its line is not on.
                let pin_of = |price: f32| {
                    let raw = line_y(price);
                    let pin = moon_chart::order_geometry::pin_line_y(raw, plot_top, plot_h);
                    (raw, pin)
                };
                // How far off the plot the closest pinned exit is, PER EDGE. Every pinned caption of
                // every live order would otherwise be shaped and drawn on one row of pixels —
                // unreadable exactly when the pin is doing its job, and unbounded in the number of
                // open orders — so only the nearest order's captions survive on each edge. Per edge
                // and not overall, or one exit pinned just under the bottom would silently take the
                // caption off a line pinned to the top, which is not a competitor for its pixels.
                // Costs one pass over a list of dozens.
                let mut nearest_pinned = [f32::INFINITY; 2];
                for label in self.panes[idx].order_labels.iter().filter(|l| l.pinned) {
                    if let (_, Some(pin)) = pin_of(label.price) {
                        let side = usize::from(pin.edge == PlotEdge::Top);
                        nearest_pinned[side] = nearest_pinned[side].min(pin.overshoot);
                    }
                }
                // Captions already placed on each edge, so the two an order carries stack inward
                // instead of printing over each other on the boundary.
                let mut pinned_rows = [0usize; 2];
                use super::caption::order_rows::{OrderCaption, layout_order_captions};
                let mut captions = std::mem::take(&mut self.panes[idx].order_caption_scratch);
                captions.clear();
                for &li in &self.panes[idx].order_label_order {
                    let order_labels = &self.panes[idx].order_labels;
                    if li >= order_labels.len() {
                        continue;
                    }
                    let label = &order_labels[li];
                    // A pinned exit line is drawn on the plot's nearer edge, so its caption has to
                    // follow it there rather than be dropped with the rest of the off-screen ones —
                    // a line with no price beside it is the half of the feature that does not work.
                    // The text is untouched: it still states the order's real percentage and size.
                    let (raw_y, pin) = if label.pinned {
                        pin_of(label.price)
                    } else {
                        (line_y(label.price), None)
                    };
                    let y = pin.map_or(raw_y, |pin| pin.y);
                    // Preserve the entire interacting order through the drag preview.
                    if let Some(pin) = pin.filter(|_| !label.interacting) {
                        let side = usize::from(pin.edge == PlotEdge::Top);
                        if pin.overshoot > nearest_pinned[side] {
                            continue;
                        }
                    }
                    if y < plot_top - label_line_h || y > plot_bottom + label_line_h {
                        continue;
                    }
                    let (dy, ay) = match pin {
                        // The line sits ON the boundary, so the caption's usual side is half of it
                        // outside the plot, over the time axis or the pane caption. It goes inward
                        // instead, one row further in for each caption already placed on THIS edge —
                        // the two edges do not share a stack.
                        Some(pin) => {
                            let top = pin.edge == PlotEdge::Top;
                            let side = usize::from(top);
                            let step = LABEL_LINE_GAP + pinned_rows[side] as f32 * label_line_h;
                            pinned_rows[side] += 1;
                            if top {
                                (y + step, 0.0)
                            } else {
                                (y - step, 1.0)
                            }
                        }
                        None if label.above => (y - LABEL_LINE_GAP, 1.0),
                        None => (y + LABEL_LINE_GAP, 0.0),
                    };
                    let metrics = measure_label_text_run(
                        &mut self.text_runs,
                        self.text_run_cursor,
                        ctx,
                        self.label_font_delta,
                        &if self.report_text.recording() {
                            report::order_text(&label.text, label.priority, label.age.is_some())
                        } else {
                            std::borrow::Cow::Borrowed(label.text.as_str())
                        },
                    );
                    captions.push(OrderCaption {
                        source: li,
                        book: false,
                        uid: label.uid,
                        secondary: label.priority == PRIO_SELL_SIZE,
                        interacting: label.interacting,
                        pinned: pin.is_some(),
                        distance: cached_last_price
                            .map_or(0.0, |current| (label.price - current).abs()),
                        top: Some(dy - ay * label_line_h - READOUT_PAD_Y),
                        x: [
                            label_x - metrics.width.as_f32() - READOUT_PAD_X,
                            label_x + READOUT_PAD_X,
                        ],
                        height: label_line_h + READOUT_PAD_Y * 2.0,
                    });
                }
                if orderbook_enabled {
                    for (li, label) in self.panes[idx].orderbook_labels.iter().enumerate() {
                        let y = line_y(label.price);
                        let Some(q) = label.notional else { continue };
                        if y < plot_top - label_line_h || y > plot_bottom + label_line_h {
                            continue;
                        }
                        let metrics = measure_label_text_run(
                            &mut self.text_runs,
                            self.text_run_cursor,
                            ctx,
                            self.label_font_delta,
                            &fmt_amount(q),
                        );
                        captions.push(OrderCaption {
                            source: li,
                            book: true,
                            uid: label.uid,
                            secondary: true,
                            interacting: label.interacting,
                            pinned: false,
                            distance: cached_last_price
                                .map_or(0.0, |current| (label.price - current).abs()),
                            top: Some(y - 2.0 - label_line_h - READOUT_PAD_Y),
                            x: [
                                zone_left,
                                zone_left + metrics.width.as_f32() + READOUT_PAD_X * 2.0,
                            ],
                            height: label_line_h + READOUT_PAD_Y * 2.0,
                        });
                    }
                }
                layout_order_captions(&mut captions, [plot_top, plot_bottom]);
                // Interacting captions paint last if two protected rows still intersect.
                captions.sort_unstable_by_key(|caption| caption.interacting);
                for caption in &captions {
                    let Some(top) = caption.top else { continue };
                    let dy = top + READOUT_PAD_Y;
                    if caption.book {
                        let label = &self.panes[idx].orderbook_labels[caption.source];
                        let Some(q) = label.notional else { continue };
                        let text = fmt_amount(q);
                        let fg = if q <= 1e-6 {
                            color(self.label_positive)
                        } else {
                            color(self.label_negative)
                        };
                        let x = zone_left + READOUT_PAD_X;
                        let m = draw_label_text_run(
                            &mut self.text_runs,
                            &mut self.text_run_cursor,
                            ctx,
                            self.label_font_delta,
                            &text,
                            x,
                            dy,
                            0.0,
                            0.0,
                            fg,
                        )?;
                        let placement = PlacedLabel {
                            x,
                            y: dy,
                            ax: 0.0,
                            ay: 0.0,
                            w: m.width.as_f32(),
                            h: m.line_height.as_f32(),
                            solid: false,
                        };
                        placed.push(placement);
                        continue;
                    }
                    let label = &self.panes[idx].order_labels[caption.source];
                    let fg = if label.color == ORDER_LABEL_NEUTRAL {
                        label_neutral
                    } else {
                        color(label.color)
                    };
                    let placement =
                        self.draw_order_label(ctx, idx, caption.source, label_x, dy, fg)?;
                    placed.push(placement);
                    // On screen now, so its next second is worth a present.
                    let drawn = &mut self.panes[idx].order_labels[caption.source];
                    if drawn.age.is_some() {
                        drawn.age_drawn = true;
                    }
                }
                self.panes[idx].order_caption_scratch = captions;
            }

            // Figure readouts: a price at the right edge for a full-width line, the move a trend
            // line describes at the end it points to, and a ratio scale's level beside each of its
            // lines. Only the readouts placed `LineSpan` — a scale's levels, a zone's width — are
            // there at rest, along with a rectangle's duration above its top-right corner.
            // Other tools read out only under the pointer or while being drawn.
            // Room a ratio scale's readouts need, taken as the WIDEST of them: the side they sit
            // on has to be decided for the whole column at once. Per label, the wide levels would
            // flip while the narrow ones stayed, tearing the column the placement exists to make.
            // Rough width only — it over-estimates, so the decision errs toward keeping the text
            // inside the plot, and no text is shaped on this path.
            let span_label_room = self.panes[idx]
                .figure_labels
                .iter()
                .filter(|l| matches!(l.place, FigLabelPlace::LineSpan { .. }))
                .map(|l| match &l.text {
                    FigLabelValue::Ready(s) => rough_label_width(s, self.label_font_delta),
                    _ => 0.0,
                })
                .fold(0.0f32, f32::max);
            for li in 0..self.panes[idx].figure_labels.len() {
                // Cloned out: a level's text is an `Arc<str>`, so this is a refcount bump, and
                // holding a borrow of the pane would block measuring through `&mut self` below.
                let label = self.panes[idx].figure_labels[li].clone();
                // Only resting line captions follow this switch. Measurements, drafts and hover
                // readouts keep their own visibility; a rectangle's duration is a measurement.
                if !label.visible(self.line_labels) {
                    continue;
                }
                let y = line_y(label.price);
                if y < plot_top - label_line_h || y > plot_bottom + label_line_h {
                    continue;
                }
                // Cull on POSITION before formatting: a scrolled-off figure must not pay for a
                // string it will never draw.
                let x_of = |t_rel: f32| plot_left + (t_rel - view.view_time0) * time_to_px;
                let node_x = match label.place {
                    FigLabelPlace::RightEdge => label_x,
                    FigLabelPlace::Above => {
                        let x = x_of(label.t_rel);
                        if x < plot_left || x > plot_right {
                            continue;
                        }
                        x
                    }
                    // The label rides the line's LEFT end, clipped INTO the plot: a scale must
                    // stay readable while any part of its lines is on screen. A ratio scale's
                    // column of levels sits at the box's anchor rather than under the pointer: with
                    // the left end as the anchor, a box drawn rightward keeps its column still while
                    // the prices in it change. A full-width line's end is the plot's left edge. The
                    // "line labels" switch is applied above, before any placement arm.
                    FigLabelPlace::LineSpan { t0_ms, t1_ms } => {
                        let (x0, x1) = (
                            x_of((t0_ms - epoch_ms) as f32),
                            x_of((t1_ms - epoch_ms) as f32),
                        );
                        if x1 < plot_left || x0 > plot_right {
                            continue;
                        }
                        x0.max(plot_left)
                    }
                };
                // A ratio level's text was rendered once at the geometry rebuild — its format is
                // pure and deliberately unlike the axis. A price and a percentage are formatted
                // HERE, where the axis's own precision lives.
                let tick = self.panes[idx].price_tick.tick();
                let Some(text) = figure_label_text(&label.text, tick) else {
                    continue;
                };
                let (x, ax, dy, ay) = match label.place {
                    // Already in the label column, which sits outside the plot when the order book
                    // is off — never gate it on the plot's own right edge.
                    FigLabelPlace::RightEdge => (label_x, 1.0, y - LABEL_LINE_GAP, 1.0),
                    FigLabelPlace::Above => {
                        // Anchored at the node, but flipped to the LEFT of it when the text would
                        // otherwise run past the plot into the order-book zone. The real width is
                        // measured ONLY near the edge, where the answer can differ — text shaping
                        // is the expensive call on this path and every label would pay for it.
                        let ax = if node_x + rough_label_width(&text, self.label_font_delta)
                            > plot_right - READOUT_PAD_X
                            && node_x + self.measure_label_text(ctx, &text).width.as_f32()
                                > plot_right
                        {
                            1.0
                        } else {
                            0.0
                        };
                        (node_x, ax, y - LABEL_LINE_GAP, 1.0)
                    }
                    // LEFT-anchored at the line's start, sitting just above the line it names: the
                    // column of numbers sits where a row is read FROM, which is where every
                    // charting package puts a ratio scale's.
                    //
                    // Flipped to the other side of the anchor when the column would otherwise run
                    // past the plot — a scale drawn against the right edge would push ELEVEN
                    // readouts over the order book at once, and figure text is not clipped there.
                    // Both room tests use the same `span_label_room`, so the whole column flips or
                    // none of it does; a column with no room on EITHER side stays on the left,
                    // where it overlaps the plot rather than the price axis beside it.
                    FigLabelPlace::LineSpan { .. } => {
                        let fits_right = node_x + READOUT_PAD_X + span_label_room <= plot_right;
                        let fits_left = node_x - READOUT_PAD_X - span_label_room >= plot_left;
                        if fits_right || !fits_left {
                            (node_x + READOUT_PAD_X, 0.0, y - LABEL_LINE_GAP, 1.0)
                        } else {
                            (node_x - READOUT_PAD_X, 1.0, y - LABEL_LINE_GAP, 1.0)
                        }
                    }
                };
                let m = draw_label_text_run(
                    &mut self.text_runs,
                    &mut self.text_run_cursor,
                    ctx,
                    self.label_font_delta,
                    &text,
                    x,
                    dy,
                    ax,
                    ay,
                    color(label.color),
                )?;
                placed.push(PlacedLabel {
                    x,
                    y: dy,
                    ax,
                    ay,
                    w: m.width.as_f32(),
                    h: m.line_height.as_f32(),
                    solid: false,
                });
            }

            // Auto-figure captions after the figure readouts: built on revisions, placed here.
            self.draw_auto_captions(
                ctx,
                idx,
                sf,
                [plot_left, plot_top, plot_right, plot_bottom],
                label_x,
                &mut placed,
            )?;

            // The current-price level's price, at the home the tab chose, on the row of the dash
            // the layers hold. After the order and figure captions, so it prints over them; before
            // the crosshair's values, which stay on top where the two meet.
            let level_axis_span = match self.panes[idx].price_level {
                Some(level) => {
                    let frame = super::price_level_caption::LevelCaptionFrame {
                        row: line_y(level.price),
                        plot_left,
                        plot_top,
                        plot_bottom,
                        zone_left,
                        pane_left,
                        pane_right,
                        axis: (!axis_hidden).then_some(axis_on_right),
                        gap: cursor_label_gap(level.thickness, sf),
                    };
                    self.draw_price_level_caption(ctx, idx, &frame, &mut placed)?
                }
                None => None,
            };

            // Sells-to-zone mode marker: a badge riding the crosshair while the mode is armed,
            // so the mode is visible where the eyes already are — Moonbot marks its own
            // cursor the same way. Deliberately NOT behind the crosshair-label switch: that switch
            // hides readouts of what the cursor is OVER, and this says what the next click DOES.
            let badge = self
                .cursor_badge
                .zip(self.cursor.filter(|cursor| cursor.pane == idx));
            // Where the badge ends, so a crosshair value placed below-right starts under it.
            let mut badge_bottom = None;
            if let Some((text, cursor)) = badge {
                let cx_log = (self.slot_origin[0] + cursor.local[0]) / sf;
                let cy_log = (self.slot_origin[1] + cursor.local[1]) / sf;
                let inside = (plot_left..=plot_right).contains(&cx_log)
                    && (plot_top..=plot_bottom).contains(&cy_log);
                if inside {
                    let metrics = self.measure_cursor_badge_text(ctx, text);
                    let (bw, bh) = (metrics.width.as_f32(), metrics.line_height.as_f32());
                    // Below-right of the crosshair, then pulled back inside the plot so a cursor at
                    // the right or bottom edge does not push the badge over the order book or off
                    // the pane. `clamp_anchor` is the module's lo-above-hi-safe clamp, which a pane
                    // narrower than the badge would otherwise hit.
                    let x = clamp_anchor(
                        cx_log + CURSOR_BADGE_DX,
                        plot_left,
                        plot_right - bw - READOUT_PAD_X,
                    );
                    let y = clamp_anchor(
                        cy_log + CURSOR_BADGE_DY,
                        plot_top,
                        plot_bottom - bh - READOUT_PAD_Y,
                    );
                    // Palette accent, not `readout_label`: this is a MODE, and the neighbouring
                    // price/time figures already use that grey. `ui_palette` is the live Moon
                    // palette uploaded on each GPUI render, so light/dark already swap it.
                    self.draw_cursor_badge_text(
                        ctx,
                        text,
                        x,
                        y,
                        0.0,
                        0.0,
                        color(self.ui_palette.accent),
                    )?;
                    // Same opaque backdrop the cursor's own values get, and for the same reason:
                    // this sits over candles. `placed` feeds the backing plates in
                    // `render_state.rs`, which is all it is for.
                    placed.push(PlacedLabel {
                        x,
                        y,
                        ax: 0.0,
                        ay: 0.0,
                        w: bw,
                        h: bh,
                        solid: true,
                    });
                    badge_bottom = Some(y + bh);
                }
            }

            // The percent ruler's readout, beside the end the pointer holds. Before the cursor's own
            // values, which are drawn later and so stay on top where the two meet.
            self.prepare_ruler_text(
                ctx,
                idx,
                sf,
                [plot_left, plot_top, plot_right, plot_bottom],
                &mut placed,
            )?;

            // A per-tab "crosshair label" checkbox in the settings popup disables cursor readout.
            let cursor = self
                .cursor
                .filter(|cursor| cursor.pane == idx)
                .filter(|_| self.cursor_labels);
            let mut skip_time_label_x = None;
            let mut skip_price_label_y = None;

            let now_ms = moon_core::util::time::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_millis() as f64);
            let right_unix = left_unix + window_ms;
            // The axis step is fitted before the crosshair readout: a sub-second step puts the
            // readout on milliseconds too. Skip fitting if neither will be drawn.
            let time_step_ms = (time_axis_visible || cursor.is_some()).then(|| {
                self.fitted_time_step_ms(ctx, left_unix, right_unix, window_ms, plot_w, now_ms)
            });
            let millis_clock = time_step_ms.is_some_and(|step| step < 1000.0);
            let mut axes = [None, None];

            if let Some(cursor) = cursor {
                self.draw_tick_volume_readout(ctx, idx, cursor, sf, &mut placed)?;
            }

            if let Some(cursor) = cursor {
                let cx_log = (self.slot_origin[0] + cursor.local[0]) / sf;
                let cy_log = (self.slot_origin[1] + cursor.local[1]) / sf;

                if cx_log >= plot_left && cx_log <= plot_right {
                    let unix = left_unix + (cx_log - plot_left) as f64 / time_to_px as f64;
                    // For a day other than today, show "DD.MM HH:MM:SS" for large timeframes/windows.
                    let label =
                        crate::chartdx::axes::format_cursor_clock(unix, millis_clock, now_ms);
                    let metrics = self.measure_label_text(ctx, &label);
                    let width = metrics.width.as_f32();
                    let line_h = metrics.line_height.as_f32();
                    let half_w = width * 0.5;
                    let x = clamp_anchor(
                        cx_log,
                        plot_left + half_w + READOUT_PAD_X + READOUT_INSET,
                        plot_right - half_w - READOUT_PAD_X - READOUT_INSET,
                    );
                    let y = pane_bottom - 1.0;
                    let dst = readout_rect_dst(x, y, metrics, 0.5, 1.0, sf);
                    self.draw_label_text(ctx, &label, x, y, 0.5, 1.0, readout)?;
                    axes[0] = Some(PlacedLabel {
                        x,
                        y,
                        ax: 0.5,
                        ay: 1.0,
                        w: width,
                        h: line_h,
                        solid: true,
                    });
                    skip_time_label_x = Some(rect_x_range_log(dst, sf));
                }

                if !axis_hidden && cy_log >= plot_top && cy_log <= plot_bottom {
                    let price = y_min + (plot_bottom - cy_log) / price_to_px.max(1e-6);
                    let label = format_price(price, self.panes[idx].price_tick.tick());
                    let metrics = self.measure_label_text(ctx, &label);
                    let width = metrics.width.as_f32();
                    let line_h = metrics.line_height.as_f32();
                    // Right places the badge at the panel's right edge beyond the book; Left uses the left gutter.
                    let x = axis_readout_x(axis_on_right, pane_left, pane_right, plot_left, width);
                    let dst = readout_rect_dst(x, cy_log, metrics, 1.0, 0.5, sf);
                    self.draw_label_text(ctx, &label, x, cy_log, 1.0, 0.5, readout)?;
                    axes[1] = Some(PlacedLabel {
                        x,
                        y: cy_log,
                        ax: 1.0,
                        ay: 0.5,
                        w: width,
                        h: line_h,
                        solid: true,
                    });
                    skip_price_label_y = Some(rect_y_range_log(dst, sf));
                }

                // The horizontal volumes under the crosshair: the rolling sum at the cursor's
                // price, both sides together, printed at the zone's edge the reader chose (Moonbot's
                // `Disp. vol`) on the crosshair's own line — the cursor layer draws that line
                // across the zone. Zero when the row is empty: the reference prints `0.00 k`
                // there rather than nothing, so an empty row reads as empty, not as no readout.
                if hvol_zone[2] >= 1.0 && cy_log >= plot_top && cy_log <= plot_bottom {
                    let price = y_min + (plot_bottom - cy_log) / price_to_px.max(1e-6);
                    let total = moon_chart::hvol::row_at(&self.panes[idx].hvol_samples, price)
                        .map_or(0.0, |r| r.buy_quote.max(0.0) + r.sell_quote.max(0.0));
                    // Named on every level the line crosses. The scale's width gate used to drop
                    // the longer tiers here and leave the line bare; placement lives in
                    // `hvol_value_caption`.
                    let zone = [
                        hvol_zone[0] / sf,
                        hvol_zone[1] / sf,
                        hvol_zone[2] / sf,
                        hvol_zone[3] / sf,
                    ];
                    if let Some(caption) = super::hvol_value_caption(
                        zone,
                        cy_log,
                        total,
                        &self.panes[idx].quote,
                        self.panes[idx].hvol_readout_left,
                        |text| {
                            super::measure_sized_text_run(
                                &mut self.text_runs,
                                self.text_run_cursor,
                                ctx,
                                text,
                                VOLUME_SCALE_FONT_SIZE,
                                VOLUME_SCALE_LINE_H,
                                VOLUME_SCALE_WEIGHT,
                            )
                            .width
                            .as_f32()
                        },
                    ) {
                        let metrics = self.draw_volume_scale_text(
                            ctx,
                            &caption.text,
                            caption.x,
                            caption.y,
                            caption.ax,
                            caption.ay,
                            hvol_ink,
                        )?;
                        if hvol_plates {
                            placed.push(PlacedLabel {
                                x: caption.x,
                                y: caption.y,
                                ax: caption.ax,
                                ay: caption.ay,
                                w: metrics.width.as_f32(),
                                h: metrics.line_height.as_f32(),
                                solid: true,
                            });
                        }
                    }
                }

                // Crosshair values — the armed order size, the book depth at the cursor, and the
                // percent from the book's best price — print at the places the tab stored for them
                // (`text::cursor_labels`). All three share a colour: green on this side of the
                // reference price, red past it.
                if cy_log >= plot_top && cy_log <= plot_bottom {
                    let cursor_price = y_min + (plot_bottom - cy_log) / price_to_px.max(1e-6);
                    // Percent and cursor color use the NEAREST side of the book, not last price, as
                    // in Moonbot: best bid when the cursor is below price, best ask when above it.
                    // Distance is measured from the execution price on the matching side, so long
                    // and short references differ because the spread shifts the percentage. See
                    // `cursor_ref_price` for why the reference comes from the whole book.
                    let book_best = self.panes[idx].book_best;
                    let cursor_ref = cached_last_price
                        .filter(|l| *l > 0.0)
                        .map(|last| cursor_ref_price(book_best, last, cursor_price));
                    let cur_col = cursor_ref
                        .map(|r| {
                            pct_hsla(r - cursor_price, self.label_positive, self.label_negative)
                        })
                        .unwrap_or(readout);
                    // Book depth at the cursor level: only with a book, and only when a level lies
                    // within a few pixels of the cursor.
                    let depth = (orderbook_enabled && !self.panes[idx].orderbook_levels.is_empty())
                        .then(|| {
                            let tol = 6.0 / price_to_px.max(1e-6);
                            nearest_orderbook_notional(
                                &self.panes[idx].orderbook_levels,
                                cursor_price,
                                tol,
                            )
                        })
                        .flatten()
                        .map(fmt_amount);
                    let texts = super::cursor_labels::CursorLabelTexts {
                        // No `$`, compact lowercase SI without forced zeroes.
                        order_size: prospective_usd.map(fmt_prospective_order_size),
                        depth,
                        percent: cursor_ref
                            .filter(|r| *r > 0.0)
                            .map(|r| fmt_pct((cursor_price - r) / r * 100.0)),
                    };
                    let frame = super::cursor_labels::CursorLabelFrame {
                        zone_left,
                        cy: cy_log,
                        cross_x: Some(cx_log),
                        // Keep the plates off the crosshair line.
                        gap: cursor_label_gap(self.cursor_thickness, sf),
                        badge_bottom,
                        pane_x: [pane_left, pane_right],
                        color: cur_col,
                    };
                    self.draw_cursor_labels(ctx, idx, &frame, &texts, &mut placed)?;
                }
            } else {
                // With no real cursor on the pane, draw the compare-mode ghost (volume/percentage
                // at the neighboring price). The helper suppresses it when a real cursor exists.
                self.draw_ghost_cursor_labels(ctx, idx, sf, &mut placed)?;
            }

            // All book readouts now have their final rectangles, even without a cursor.
            self.layout_ladder_text(ctx, idx, sf, ladder::LadderPass::Draw(&placed))?;

            // Axis labels must not suppress nearby order-book rows.
            placed.extend(axes.into_iter().flatten());
            self.panes[idx].label_placed = placed;

            // Price labels use fixed height fractions matching the STATIC horizontal grid lines
            // (Moonbot model: the grid stays fixed while labels move). Display the exact non-round
            // price at each line. Time labels follow a different model: round local-time boundaries
            // positioned from time coordinates, independently of the fixed vertical grid lines.
            // Label internal horizontal lines only, omitting plot-frame edges and any label
            // overlapped by the cursor readout.
            let min_v_gap = LINE_H;
            let mut last_y = f32::INFINITY;
            let n_horiz = GRID_N_HORIZ as i32;
            for k in 1..n_horiz {
                if axis_hidden {
                    break;
                }
                let frac = k as f32 / GRID_N_HORIZ;
                let y = (plot_top + frac * plot_h).round();
                let price = y_min + (plot_bottom - y) / price_to_px.max(1e-6);
                let overlaps_readout = skip_price_label_y
                    .is_some_and(|(top, bottom)| y >= top - 1.0 && y <= bottom + 1.0);
                // The level's axis plate stays on screen while the pointer is away, so a grid label
                // whose text would touch it — not just one centred inside it — gives way.
                let overlaps_level = level_axis_span.is_some_and(|(top, bottom)| {
                    y >= top - LINE_H * 0.5 && y <= bottom + LINE_H * 0.5
                });
                if y >= plot_top - 1.0
                    && !overlaps_level
                    && y <= plot_bottom + 1.0
                    && !overlaps_readout
                    && (last_y - y).abs() >= min_v_gap
                {
                    let label = format_price(price, self.panes[idx].price_tick.tick());
                    let metrics = self.draw_text(ctx, &label, axis_label_x, y, 1.0, 0.5, ink)?;
                    price_axis_width =
                        price_axis_width.max(metrics.width.as_f32() + PRICE_AXIS_PAD_X);
                    last_y = y;
                }
            }

            // Place time labels at ROUND local-time boundaries (`time_step`: 10 ms to 12 h, then
            // days and calendar months, the densest step whose measured captions fit). Fixed window
            // fractions previously produced non-round times with uneven steps, such as 19:46,
            // 19:56, 20:05 (+10, then +9).
            if !time_axis_visible {
                continue;
            }
            // Fitted above whenever the axis is visible.
            let Some(step_ms) = time_step_ms else {
                continue;
            };
            let kind = moon_chart::axes::TimeCaptionKind::of_step(step_ms / 1000.0);
            let millis_step = kind == moon_chart::axes::TimeCaptionKind::Millis;
            let with_sec = millis_step || kind == moon_chart::axes::TimeCaptionKind::Seconds;
            // Day and month steps land on local midnights: the date is the whole caption.
            let date_only = kind == moon_chart::axes::TimeCaptionKind::Date;
            // Thin labels horizontally in narrow windows. The kept set ignores the crosshair; the
            // readout plate only hides the one it covers (`TimeCaptionWalk` says why).
            let mut walk = moon_chart::axes::TimeCaptionWalk::new(plot_left, plot_right);
            for unix in crate::chartdx::axes::aligned_ticks_ms(left_unix, right_unix + 0.5, step_ms)
            {
                // The rightmost ~10% is future space beyond the live edge; do not label times that
                // have not occurred, which would be confusing near the order-book boundary.
                if now_ms > 0.0 && unix > now_ms {
                    break;
                }
                let x = plot_left + ((unix - left_unix) / window_ms) as f32 * plot_w;
                // Clock captions carry a "DD.MM" date outside the current day; without it,
                // labels in windows spanning several days appeared to run backward.
                let label = if date_only {
                    crate::chartdx::axes::format_date_caption(unix)
                } else if !millis_step || (unix.round() as i64).rem_euclid(1000) == 0 {
                    crate::chartdx::axes::format_clock_dated(unix, with_sec, now_ms)
                } else if walk.is_empty() {
                    // The leftmost caption of a millisecond row carries the whole clock, so a
                    // window that holds no whole second still says which second it shows.
                    crate::chartdx::axes::format_clock_dated_ms(unix.round() as i64, now_ms as i64)
                } else {
                    crate::chartdx::axes::format_millis_caption(unix)
                };
                let metrics = self.measure_text(ctx, &label);
                let half_w = metrics.width.as_f32() * 0.5;
                let left = x - half_w;
                let right = x + half_w;
                let overlaps_readout = skip_time_label_x.is_some_and(|(skip_left, skip_right)| {
                    right >= skip_left && left <= skip_right
                });
                if walk.place(left, right, overlaps_readout) {
                    self.draw_text(ctx, &label, x, pane_bottom - 2.0, 0.5, 1.0, ink)?;
                }
            }
        }

        // Commit the shot's proof HERE and nowhere earlier: every fallible draw above has now
        // succeeded, so this pass will return `Ok` and its text frame will be accepted. Latched
        // rather than assigned, so a later caption-less frame cannot retract a proof the shot has
        // already been told about.
        if shot_caption_drawn_now {
            let device_gen = self
                .panes
                .iter()
                .map(|pane| pane.layers.device_gen())
                .max()
                .unwrap_or(0);
            self.note_shot_caption_drawn(device_gen);
        }

        // Keep the previous plates if shaping failed and the canvas retains its previous text.
        self.sync_readout_params();

        if self.text_run_cursor < self.text_runs.len() {
            for run in &mut self.text_runs[self.text_run_cursor..] {
                run.clear();
            }
        }
        self.report_text.finish(ctx);
        Ok((price_axis_width > 0.0).then_some(price_axis_width))
    }

    /// The round time-axis step for one pane's window, fitted to captions measured in the axis
    /// font.
    ///
    /// One caption of each kind is measured. The left edge decides whether clocks carry a date (a
    /// window reaching back past today does); a 1 January date prints as a shorter year, so the
    /// wider of the two edges stands for dates.
    ///
    /// Args:
    ///     ctx: Text context the captions are measured in.
    ///     left_unix: Window start in UTC Unix milliseconds.
    ///     right_unix: Window end in UTC Unix milliseconds.
    ///     window_ms: Window width in milliseconds.
    ///     plot_w: Plot width in logical pixels.
    ///     now_ms: Current UTC Unix milliseconds, for the dated-clock decision.
    ///
    /// Returns:
    ///     The step in milliseconds, from 10 ms up to twelve months.
    fn fitted_time_step_ms(
        &mut self,
        ctx: &GpuCanvasTextContext<'_>,
        left_unix: f64,
        right_unix: f64,
        window_ms: f64,
        plot_w: f32,
        now_ms: f64,
    ) -> f64 {
        let mut width_of = |label: String| self.measure_text(ctx, &label).width.as_f32();
        let widths = moon_chart::axes::TimeCaptionWidths {
            millis: width_of(crate::chartdx::axes::format_millis_caption(left_unix)),
            seconds: width_of(crate::chartdx::axes::format_clock_dated(
                left_unix, true, now_ms,
            )),
            minutes: width_of(crate::chartdx::axes::format_clock_dated(
                left_unix, false, now_ms,
            )),
            date: width_of(crate::chartdx::axes::format_date_caption(left_unix)).max(width_of(
                crate::chartdx::axes::format_date_caption(right_unix),
            )),
        };
        moon_chart::axes::time_step(window_ms / 1000.0, plot_w, &widths) * 1000.0
    }
}
