// A labelled range slider for the trade bar.
//
// Owns: nothing.
// Exports: barSlider.
// Must not: store its value: the caller does.

/** A labelled range slider for the bar: `min`..`max` in `step`, `value`, and its read-out. */
export function barSlider(min, max, step, value, label) {
    var slider = document.createElement("input");
    slider.type = "range";
    slider.min = String(min);
    slider.max = String(max);
    slider.step = String(step);
    slider.value = String(value);
    slider.className = "bar-slider";
    slider.setAttribute("aria-label", label);
    return slider;
}
