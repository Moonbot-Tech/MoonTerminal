// The page's labels, injected by the host into index.html as window.telegramLabels.
//
// Owns: the label map.
// Exports: labels, tr, trf and pluralForm.
// Must not: hold a text literal of its own: every visible word comes from the host's map.

export const labels = window.telegramLabels || {};

export function tr(key) {
    var value = labels[key];
    return typeof value === "string" ? value : "";
}

export function trf(key, vars) {
    var s = tr(key);
    for (var k in vars) {
        if (Object.prototype.hasOwnProperty.call(vars, k)) s = s.split("{" + k + "}").join(String(vars[k]));
    }
    return s;
}

// Plural form for a count: "one", "few" or "many" (other falls to many).
export function pluralForm(n) {
    var form = "many";
    try {
        form = new Intl.PluralRules(labels.locale || "en").select(n);
    } catch (err) {
        form = n === 1 ? "one" : "many";
    }
    return form === "one" || form === "few" ? form : "many";
}
