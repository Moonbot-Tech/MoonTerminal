// TickChart's input: drag, pinch, wheel, taps, holds and the line drags.
//
// Owns: nothing beyond the per-gesture state kept on the chart.
// Exports: gesturesMethods (prototype methods).
// Must not: send an order: a tap or a line drop goes out through the chart's options.

import { clamp01, finiteNumber } from "../core/format.js";
import { hapticSelection } from "../core/haptics.js";
import { pageVisible } from "../core/telegram.js";
import { CENTER_HOLD_MS, CHART_DOUBLE_TAP_MS, CHART_DOUBLE_TAP_PX, CHART_DRAG_START_PX, CHART_HOLD_MS, LIVE_BREAK_HYSTERESIS_PX, LIVE_BREAK_SPEED, LIVE_BREAK_WINDOW_MS, PINCH_MIN_PX, SCALE_DRAG_PX, SCALE_MAX_PCT, SCALE_MIN_PCT, TWO_TAP_MS, WHEEL_DELTA_PER_NOTCH, WHEEL_LINES_PER_NOTCH, WHEEL_MAX_NOTCHES, WHEEL_PAN_PX_PER_NOTCH, WHEEL_PINCH_PX_PER_2X, WHEEL_PX_PER_2X } from "./constants.js";

// TickChart methods of this subject; tick-chart.js puts them on the prototype.
export const gesturesMethods = {
    /** Bind input once. Both pinch axes share a single fit and draw per move. */
    bind: function () {
        var self = this;
        var cv = this.canvas;
        // Fingers on the chart by pointer id: {x, y} in client px.
        var points = {};
        var drag = null;
        var pinch = null;
        // Long press: a held finger turns into a crosshair that follows it until it lifts.
        var hold = null;
        var scrub = false;
        // The finger that picks an order's price: {id, side, direct, out}. A held side button
        // (or, on spot, the book itself) arms it; the price line follows the finger, the order
        // goes on release, and a finger that left the book (or the chart) on the way sends nothing.
        var tradeTap = null;
        // The first tap of a double tap on the book, when a spot order wants two.
        var bookTap = null;
        // The last tap, for a double tap that returns the view home (or, in cursor mode, trades).
        var lastTap = null;
        // Cursor mode: the cursor a finger moves like a touchpad, and a two-finger tap's state.
        var twoTap = null;
        // The right mouse button held: its drag up or down stretches the prices.
        var rightDrag = null;
        // The chart with a scale control also moves up and down under a finger.
        function pansPrice() {
            return !!self.opts.scale;
        }
        function stopHold() {
            if (hold) clearTimeout(hold);
            hold = null;
        }
        self.stopHold = stopHold;
        function rel(e) {
            var box = cv.getBoundingClientRect();
            return { x: e.clientX - box.left, y: e.clientY - box.top };
        }
        function crossAt(x, y) {
            var box = cv.getBoundingClientRect();
            self.markTip = null;
            self.cross = { x: x - box.left, y: y - box.top };
            self.draw();
        }
        function active() {
            var list = [];
            var id;
            for (id in points) {
                if (Object.prototype.hasOwnProperty.call(points, id)) list.push(points[id]);
            }
            return list;
        }
        function cursorMode() {
            return !!(self.opts.cursorMode && self.opts.cursorMode());
        }
        // The price line of the finger picking an order, or none once it left the zone.
        function preview(point, side) {
            var pick = self.orderPrice(point.y);
            self.preview = pick ? { x: point.x, y: point.y, price: pick.price, text: pick.text, side: side } : null;
            self.draw();
        }
        function dropPreview() {
            if (!self.preview) return;
            self.preview = null;
            self.draw();
        }
        /** Check the drawn decimal before recording a click or releasing a preview or line. */
        function painted(pick) {
            var tag = self.priceTag;
            if (pick && tag && tag.visible && tag.text === pick.text && tag.side === pick.side &&
                pageVisible() && cv.getClientRects().length) return true;
            lastTap = bookTap = null;
            if (self.opts.onTradeMiss) self.opts.onTradeMiss("moved");
            return false;
        }
        /** A mouse Long may need two accepted left presses. Touch already counted its taps. */
        function tradeAtCursor(kind, mouse) {
            var c = self.cursor;
            if (!c || !self.orderZone(c.x, c.y) || !self.opts.cursorSide) return false;
            var previous = lastTap;
            lastTap = null;
            var side = self.opts.cursorSide(kind);
            // The tag owns the exact decimal string, including a snapped book quote.
            var pick = c.pick;
            if (!side || !painted(pick)) return true;
            if (mouse && kind === "long" && !(self.opts.spotSingle && self.opts.spotSingle())) {
                if (!previous || !previous.mouse || Date.now() - previous.at > CHART_DOUBLE_TAP_MS ||
                    Math.abs(c.y - previous.y) > CHART_DOUBLE_TAP_PX) {
                    lastTap = { at: Date.now(), y: c.y, mouse: true };
                    return true;
                }
            }
            if (self.opts.onTradeTap) self.opts.onTradeTap(pick.price, side, pick.text);
            return true;
        }
        cv.addEventListener("pointerdown", function (e) {
            if (cv.setPointerCapture) {
                try { cv.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer has no capture */ }
            }
            var at = rel(e);
            // A second finger cannot start another price pick over a held order line.
            if (self.dragLine) return;
            // A side button (Long, Short, Buy, Take) is held: this finger only picks a price.
            var side = self.opts.armed ? self.opts.armed() : null;
            if (side && !tradeTap) {
                if (!self.orderZone(at.x, at.y)) {
                    // With a book the price is picked on it; a tap on the plot says so.
                    if (self.opts.onTradeMiss) self.opts.onTradeMiss();
                    return;
                }
                tradeTap = { id: e.pointerId, side: side, direct: false, out: false };
                preview(at, side);
                return;
            }
            if (tradeTap && tradeTap.direct && !tradeTap.out) {
                // A second finger on a spot book tap: nothing is bought, and this finger only pans;
                // the pick stays cancelled until its own finger lifts.
                tradeTap.out = true;
                dropPreview();
            }
            // Spot: the book itself takes a tap as a Buy (once or twice, as the mode says).
            if (!tradeTap && e.button !== 2 && !cursorMode() && self.bookWidth && at.x >= self.bookX && self.priceAt(at.y) != null && !active().length) {
                var direct = self.opts.bookTap ? self.opts.bookTap() : null;
                if (direct) {
                    tradeTap = { id: e.pointerId, side: direct, direct: true, out: false, y: at.y };
                    preview(at, direct);
                    return;
                }
            }
            if (cursorMode() && e.pointerType === "mouse") {
                // A book quote can expire between hover and press. Only the tag already
                // painted at this pointer can trade; a new position needs another press.
                var match = self.cursor && self.cursor.x === at.x && self.cursor.y === at.y;
                if (!match) {
                    self.cursor = at;
                    self.draw();
                }
                if (self.orderZone(at.x, at.y)) {
                    if (!match) painted(null);
                    else if (e.button === 2) tradeAtCursor("short", true);
                    else if (e.button === 0) tradeAtCursor("long", true);
                    return;
                }
            }
            if (e.pointerType === "mouse" && e.button === 2 && self.opts.scale && self.opts.onScale) {
                rightDrag = { id: e.pointerId, y: e.clientY, scale: self.opts.scale() > 0 ? self.opts.scale() : self.scaleNow() };
                return;
            }
            points[e.pointerId] = { x: e.clientX, y: e.clientY };
            var list = active();
            stopHold();
            if (self.recentre) clearTimeout(self.recentre);
            self.recentre = null;
            if (list.length === 2) {
                var sy = self.scaleNow();
                pinch = {
                    dx: Math.abs(list[0].x - list[1].x),
                    dy: Math.abs(list[0].y - list[1].y),
                    mid: (list[0].x + list[1].x) / 2,
                    from: self.view.from,
                    to: self.view.to,
                    scale: self.opts.scale && self.opts.onScale ? (self.opts.scale() > 0 ? self.opts.scale() : sy) : null,
                    moved: false
                };
                twoTap = { at: Date.now() };
                drag = null;
                scrub = false;
            } else if (list.length === 1) {
                twoTap = null;
                drag = { x: e.clientX, y: e.clientY, lastX: e.clientX, lastY: e.clientY, moved: false, hold: liveHold(), shift: self.priceShift || 0, cursor: self.cursor ? { x: self.cursor.x, y: self.cursor.y } : null };
                var hx = e.clientX;
                var hy = e.clientY;
                var holdId = e.pointerId;
                hold = setTimeout(function () {
                    hold = null;
                    if (!drag || drag.moved || pinch) return;
                    drag = null;
                    hapticSelection();
                    // Held on one of the chat's own lines: the line follows the finger instead.
                    var near = self.opts.onLineMove ? self.lineNear(hy - cv.getBoundingClientRect().top) : null;
                    // A line whose order (or the shown market) has a write still being checked stays put.
                    var line = near && (!self.opts.canMove || self.opts.canMove(near)) ? near : null;
                    if (line) {
                        self.cross = null;
                        self.markTip = null;
                        // The line keeps where it was grabbed: it moves by the finger's travel,
                        // and only once that travel is deliberate (`live`).
                        // A line grabbed where it is pinned to the edge goes to wherever the finger
                        // takes it: its price is far off the plot (panels/chart/trade.rs).
                        self.dragLine = { side: "move", level: line, price: line.price, id: holdId, grabY: hy - cv.getBoundingClientRect().top, live: false, pinned: self.levelPinned(line) };
                        self.draw();
                        return;
                    }
                    if (cursorMode()) return;
                    scrub = true;
                    crossAt(hx, hy);
                }, CHART_HOLD_MS);
            }
        });
        cv.addEventListener("pointermove", function (e) {
            if (tradeTap && tradeTap.id === e.pointerId) {
                if (tradeTap.out) return;
                var p = rel(e);
                // Off the book (or the chart) before release: this pick is cancelled. A spot book
                // touch held by no button is cancelled by any travel too: that is a scroll.
                if (!self.orderZone(p.x, p.y) || (tradeTap.direct && Math.abs(p.y - tradeTap.y) > CHART_DOUBLE_TAP_PX)) {
                    tradeTap.out = true;
                    // Some browsers deliver a final move even if the pointer stayed still.
                    if (self.preview && !self.orderZone(self.preview.x, self.preview.y)) painted(null);
                    dropPreview();
                    hapticSelection();
                    return;
                }
                preview(p, tradeTap.side);
                return;
            }
            if (rightDrag && rightDrag.id === e.pointerId) {
                if (rightDrag.scale != null) {
                    var dragged = rightDrag.scale * Math.pow(2, (e.clientY - rightDrag.y) / SCALE_DRAG_PX);
                    self.opts.onScale(Math.round(Math.min(SCALE_MAX_PCT, Math.max(SCALE_MIN_PCT, dragged)) * 100) / 100);
                    self.fitY();
                    self.draw();
                }
                return;
            }
            if (!Object.prototype.hasOwnProperty.call(points, e.pointerId)) {
                // A mouse hovering in cursor mode carries the cursor.
                if (e.pointerType === "mouse" && cursorMode()) {
                    self.cursor = rel(e);
                    self.draw();
                }
                return;
            }
            points[e.pointerId] = { x: e.clientX, y: e.clientY };
            if (self.dragLine) {
                // Only the finger that picked the line moves it; a palm or a second finger does not.
                if (e.pointerId !== self.dragLine.id) return;
                var dl = self.dragLine;
                var y = e.clientY - cv.getBoundingClientRect().top;
                if (!dl.live) {
                    // A trembling finger is not a drag: the line waits for a deliberate move.
                    if (Math.abs(y - dl.grabY) < CHART_DRAG_START_PX) return;
                    dl.live = true;
                }
                var base = self.currentLine(dl.level);
                var per = self.pricePerPx();
                var under = dl.pinned ? self.priceAt(y) : null;
                if (dl.pinned) {
                    if (under != null) dl.price = under;
                } else if (base && per != null) dl.price = base.price - (y - dl.grabY) * per;
                self.draw();
                return;
            }
            if (scrub) {
                crossAt(e.clientX, e.clientY);
                return;
            }
            var list = active();
            if (pinch && list.length === 2) {
                var dx = Math.abs(list[0].x - list[1].x);
                var dy = Math.abs(list[0].y - list[1].y);
                if (Math.abs(dx - pinch.dx) > 6 || Math.abs(dy - pinch.dy) > 6) pinch.moved = true;
                // Spread across stretches time, spread up and down stretches the prices, each
                // once the fingers stand apart enough along it to measure. Time is stretched from
                // the window the pinch began on, pinned to the live edge while live (the phone's
                // only zoom plays the terminal's unmodified wheel), else about the fingers.
                var vertical = pinch.scale != null && pinch.dy > PINCH_MIN_PX && dy > PINCH_MIN_PX;
                if (vertical) {
                    var pct = Math.min(SCALE_MAX_PCT, Math.max(SCALE_MIN_PCT, pinch.scale * pinch.dy / dy));
                    self.opts.onScale(Math.round(pct * 100) / 100, true);
                    pinch.scaled = true;
                }
                if (pinch.dx > PINCH_MIN_PX && dx > PINCH_MIN_PX) {
                    var fx = clamp01((pinch.mid - cv.getBoundingClientRect().left) / self.plotWidth());
                    self.zoomSpan((pinch.to - pinch.from) * pinch.dx / dx, fx, true, pinch);
                } else if (vertical) {
                    self.fitY();
                    self.draw();
                }
                return;
            }
            if (!drag) return;
            var mx = e.clientX - drag.x;
            var my = e.clientY - drag.y;
            if (Math.abs(mx) > 3 || ((cursorMode() || pansPrice()) && Math.abs(my) > 3)) drag.moved = true;
            if (!drag.moved) return;
            stopHold();
            if (cursorMode()) {
                // The finger moves the cursor by its own travel, like a touchpad.
                var box = cv.getBoundingClientRect();
                var start = drag.cursor || { x: drag.x - box.left, y: drag.y - box.top };
                self.cursor = { x: Math.max(0, Math.min(box.width - 1, start.x + mx)), y: Math.max(0, Math.min(box.height - 1, start.y + my)) };
                self.draw();
                return;
            }
            self.cross = null;
            var stepX = e.clientX - drag.lastX;
            var stepY = e.clientY - drag.lastY;
            drag.lastX = e.clientX;
            drag.lastY = e.clientY;
            if (pansPrice()) {
                // The prices follow the finger up and down on every drag.
                var per = self.pricePerPx();
                if (per != null) self.priceShift = drag.shift + my * per;
            }
            if (self.follow && self.canFollow()) {
                // On the live edge, as the terminal's drag: time stays live until a flick toward
                // the past carries the drag clear of the pull-back, then moves by all of it.
                // A chart whose prices do not move under the finger (the order sheet) has nothing
                // for a slow drag to move but time, so there it leaves past the drag threshold.
                holdStep(drag.hold, stepX, stepY, Date.now());
                if (holdBreaks(drag.hold, self.rejoinPx()) || (!pansPrice() && Math.abs(drag.hold.travel) > CHART_DRAG_START_PX)) {
                    self.panX(drag.hold.travel);
                    drag.hold = liveHold();
                } else if (!pansPrice()) {
                    return;
                }
                self.userMoved();
                return;
            }
            if (stepX) {
                self.panX(stepX);
                // Pulled back onto the live edge mid-drag: leaving again takes a new flick.
                if (self.follow) drag.hold = liveHold();
            }
            self.userMoved();
        });
        /** Validate the last drawn quote before clearing the gesture and redrawing the plot. */
        function release(e, tapped) {
            stopHold();
            if (rightDrag && rightDrag.id === e.pointerId) {
                rightDrag = null;
                return;
            }
            if (self.priceShift && !self.recentre && Object.prototype.hasOwnProperty.call(points, e.pointerId) && active().length === 1) {
                // The prices moved by the finger return to the centre a while after it lifts.
                self.recentre = setTimeout(function () {
                    self.recentre = null;
                    self.priceShift = 0;
                    // As the terminal's Center chart: the price itself back at the centre.
                    self.yMid = null;
                    self.fitY();
                    self.draw();
                }, CENTER_HOLD_MS);
            }
            if (tradeTap && tradeTap.id === e.pointerId) {
                var picked = tradeTap;
                var shown = self.preview;
                tradeTap = null;
                var p = rel(e);
                // A new book can exclude a stationary pick without a pointermove.
                var accepted = tapped && !picked.out && painted(self.orderZone(p.x, p.y) ? shown : null);
                dropPreview();
                if (!accepted) return;
                if (picked.direct && self.opts.spotSingle && !self.opts.spotSingle()) {
                    // A spot order wants a double tap: the first one only remembers the row.
                    if (!(bookTap && Date.now() - bookTap.at <= CHART_DOUBLE_TAP_MS && Math.abs(p.y - bookTap.y) <= CHART_DOUBLE_TAP_PX)) {
                        bookTap = { at: Date.now(), y: p.y };
                        return;
                    }
                }
                bookTap = null;
                if (self.opts.onTradeTap) self.opts.onTradeTap(shown.price, picked.side, shown.text);
                return;
            }
            if (self.dragLine && e.pointerId !== self.dragLine.id) {
                // Another finger during a drag only leaves: it never starts a pinch afterwards.
                delete points[e.pointerId];
                pinch = null;
                return;
            }
            if (self.dragLine) {
                // The new price is sent once, on release; a cancelled pointer sends nothing.
                var moving = self.dragLine;
                var now = self.currentLine(moving.level);
                var send = tapped && moving.live && now && moving.price !== now.price && self.opts.onLineMove && painted(moving);
                self.dragLine = null;
                delete points[e.pointerId];
                drag = null;
                pinch = null;
                self.draw();
                if (send) self.opts.onLineMove(now, moving.text);
                return;
            }
            if (!Object.prototype.hasOwnProperty.call(points, e.pointerId)) return;
            var tap = tapped && drag && !drag.moved && !pinch && !scrub;
            var two = pinch && twoTap && !pinch.moved && Date.now() - twoTap.at <= TWO_TAP_MS;
            delete points[e.pointerId];
            if (two && tapped && cursorMode()) {
                // A two-finger tap in cursor mode: Short at the cursor, as a touchpad's right click.
                twoTap = null;
                tradeAtCursor("short");
            }
            if (scrub) {
                // The crosshair stays where the finger lifted, as a tap would leave it.
                scrub = false;
                drag = null;
                lastTap = null;
                return;
            }
            var box = cv.getBoundingClientRect();
            var x = e.clientX - box.left;
            var y = e.clientY - box.top;
            if (tap && lastTap && !lastTap.mouse && Date.now() - lastTap.at <= CHART_DOUBLE_TAP_MS
                && Math.abs(x - lastTap.x) <= CHART_DOUBLE_TAP_PX && Math.abs(y - lastTap.y) <= CHART_DOUBLE_TAP_PX) {
                lastTap = null;
                tap = false;
                hapticSelection();
                // Cursor mode: a double tap is Long at the cursor on the book; elsewhere (and
                // in sensor mode) it returns the view home, the crosshair going with it.
                if (!(cursorMode() && tradeAtCursor("long"))) self.resetView();
            } else if (tap) {
                lastTap = { at: Date.now(), x: x, y: y };
            }
            if (tap && !cursorMode()) {
                // A tap on a marker that carries a tip opens it; anywhere else places the crosshair.
                var hit = null;
                var best = 18;
                var m;
                for (m = 0; m < self.marks.length; m++) {
                    var mk = self.marks[m];
                    if (!mk.tip || mk.hx == null) continue;
                    var d = Math.sqrt((mk.hx - x) * (mk.hx - x) + (mk.hy - y) * (mk.hy - y));
                    if (d < best) {
                        best = d;
                        hit = mk;
                    }
                }
                self.markTip = hit;
                self.cross = hit ? null : { x: x, y: y };
                self.draw();
            }
            var list = active();
            if (list.length < 2) {
                if (pinch && pinch.scaled && self.opts.onScaleEnd) self.opts.onScaleEnd();
                pinch = null;
            }
            drag = list.length === 1 ? { x: list[0].x, y: list[0].y, lastX: list[0].x, lastY: list[0].y, moved: true, hold: liveHold(), shift: self.priceShift || 0, cursor: self.cursor } : null;
        }
        cv.addEventListener("pointerup", function (e) { release(e, true); });
        cv.addEventListener("pointercancel", function (e) { release(e, false); });
        cv.addEventListener("contextmenu", function (e) {
            // The right button trades in cursor mode; the browser's menu never opens on the chart.
            e.preventDefault();
        });
        cv.addEventListener("wheel", function (e) {
            e.preventDefault();
            // The terminal's wheel (chartdx/input.rs, panels/chart/render_input.rs): unmodified
            // it zooms time, a live chart keeping its live edge; Ctrl zooms about the cursor;
            // Shift or Alt pans. A Shift wheel the platform moved onto X is read from X.
            var dy = e.deltaY;
            var steps = e.wheelDeltaY;
            var horizontal = !e.ctrlKey && Math.abs(e.deltaX) > Math.abs(dy);
            if (horizontal) {
                dy = e.deltaX;
                steps = e.wheelDeltaX;
            }
            if (!dy || !isFinite(dy)) return;
            var notches = wheelNotches(dy, e.deltaMode, steps);
            if ((horizontal || e.shiftKey || e.altKey) && !e.ctrlKey) {
                // Native horizontal scrolling moves the viewport, while panX moves the content.
                // Preserve the terminal's Shift/Alt wheel convention.
                var distance = notches != null ? -notches * WHEEL_PAN_PX_PER_NOTCH : dy;
                self.panX(horizontal && !e.shiftKey && !e.altKey ? -distance : distance);
                self.userMoved();
                return;
            }
            var fx = clamp01((e.clientX - cv.getBoundingClientRect().left) / self.plotWidth());
            if (notches != null) self.zoomBy(Math.pow(2, notches), fx, !e.ctrlKey);
            // Ctrl with pixel deltas is a trackpad pinch: pinned to the live edge, as a touch one.
            else if (e.ctrlKey) self.zoomBy(Math.pow(2, -dy / WHEEL_PINCH_PX_PER_2X), fx, true);
            else self.zoomBy(Math.pow(2, -dy / WHEEL_PX_PER_2X), fx, true);
        }, { passive: false });
    }
};

// A drag's hold on the live edge (the terminal's LiveHold): its travel toward the past and the
// speed window that tells a flick from a slow drag.
function liveHold() {
    return { travel: 0, start: null, dx: 0, dy: 0, flicked: false };
}

// Count one move of a held drag: `dx` toward the past is positive, `now` in ms. The first move
// only starts the clock: it carries travel from before the hold began.
function holdStep(hold, dx, dy, now) {
    hold.travel += dx;
    if (hold.start == null) {
        hold.start = now;
        return;
    }
    hold.dx += dx;
    hold.dy += dy;
    var elapsed = Math.max(now - hold.start, LIVE_BREAK_WINDOW_MS);
    if (hold.dx >= LIVE_BREAK_SPEED * elapsed && hold.dx >= Math.abs(hold.dy)) hold.flicked = true;
    if (now - hold.start >= LIVE_BREAK_WINDOW_MS) {
        hold.start = now;
        hold.dx = 0;
        hold.dy = 0;
    }
}

// Whether a held drag flicked and carried the chart clear of the pull-back radius `rejoin`.
function holdBreaks(hold, rejoin) {
    return hold.flicked && hold.travel >= rejoin + LIVE_BREAK_HYSTERESIS_PX;
}

// Signed wheel notches of one event (up is positive), or null for a trackpad's pixel deltas.
// `dy` is the event's delta (down positive), `mode` its deltaMode, `steps` its wheelDeltaY:
// a mouse wheel reports that in steps of 120, a trackpad does not.
function wheelNotches(dy, mode, steps) {
    var notches;
    if (mode === 1) notches = -dy / WHEEL_LINES_PER_NOTCH;
    else if (mode === 2) notches = dy > 0 ? -1 : 1;
    else if (finiteNumber(steps) && steps !== 0 && steps % WHEEL_DELTA_PER_NOTCH === 0) notches = steps / WHEEL_DELTA_PER_NOTCH;
    else return null;
    return Math.max(-WHEEL_MAX_NOTCHES, Math.min(WHEEL_MAX_NOTCHES, notches));
}
