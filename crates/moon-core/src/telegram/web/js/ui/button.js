// The plain button component.
//
// Owns: nothing.
// Exports: button.
// Must not: style itself: the class names come from the caller and the stylesheets.

export function button(className, label, onClick) {
    var node = document.createElement("button");
    node.type = "button";
    node.className = className;
    node.textContent = label;
    node.addEventListener("click", onClick);
    return node;
}
