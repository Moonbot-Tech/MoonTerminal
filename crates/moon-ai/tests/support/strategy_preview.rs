use serde_json::{Value, json};

/// The same 500-edit request shape through HTTP and Unix, with substantive editable coin lists.
pub fn at_size(core: &str, bytes: usize) -> Value {
    let coins = (1..=17)
        .map(|number| format!("QA{number:02}"))
        .collect::<Vec<_>>()
        .join(",");
    let edits = (1..=500)
        .map(|id| json!({"id":id.to_string(),"fields":{"CoinsWhiteList":coins}}))
        .collect::<Vec<_>>();
    let mut args = json!({"core":core,"action":{"kind":"strategy_edit","edits":edits}});
    let extra = bytes - args.to_string().len();
    for (index, edit) in args["action"]["edits"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let count = extra.saturating_sub(index * 5).min(5);
        edit["fields"]["CoinsWhiteList"] = json!(format!("{coins}{}", "Q".repeat(count)));
    }
    assert_eq!(args.to_string().len(), bytes);
    args
}
