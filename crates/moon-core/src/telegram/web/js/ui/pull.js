// The pull-to-refresh disc and the pending read it starts.
//
// Owns: the indicator under the header and its drag and request states.
// Exports: paintPull, setSpinning, PULL_TRIGGER_PX.
// Must not: start reads or decide whether a gesture belongs to the chart.

const node = document.getElementById("pull-refresh");

// Pulling the list down from its top past this refreshes it; the indicator stops here.
export const PULL_TRIGGER_PX = 72;

const PULL_MAX_PX = 110;

/** Draw the pull disc `dy` px down; null hides it. */
export function paintPull(dy) {
    var main = document.getElementById("app-main");
    if (dy == null) {
        main.style.removeProperty("--pull-space");
        node.classList.remove("pulling", "armed");
        node.style.removeProperty("--pull-turn");
        node.style.transform = "";
        node.style.opacity = "";
        return;
    }
    var y = Math.max(0, Math.min(PULL_MAX_PX, dy));
    main.style.setProperty("--pull-space", y + "px");
    node.classList.add("pulling");
    node.classList.toggle("armed", y >= PULL_TRIGGER_PX);
    node.style.opacity = String(Math.min(1, y / PULL_TRIGGER_PX));
    var offset = y - node.offsetHeight;
    node.style.transform = "translate(-50%, " + Math.min(offset, offset / 2).toFixed(1) + "px)";
    node.style.setProperty("--pull-turn", (y * 3).toFixed(0) + "deg");
}

/** Let CSS take over from the drag when the user releases the disc. */
export function setSpinning(on) {
    node.classList.toggle("spinning", on);
}
