# moon-core-settings

Read and edit the supported portion of a MoonBot core's full MoonProto `SharedConfig`.
`core_config_from_proto` turns a retained snapshot into a typed `CoreConfig`.
`FieldMask` describes which sections a caller intends to write. The crate can be used
without MoonTerminal's session or windowing crates.

## Settings groups

All rows below are readable through `CoreConfig`. The table gives the public write
selector and documented units for the fields it describes. Booleans, text, lists,
and selectors carry no physical unit. Keep the snapshot's raw value when the
unit or encoding is undocumented and the field is outside your edit.

| Group | Write selector | Meaning and units |
|---|---|---|
| General | `with_general` | Take-profit and trailing distances are percentages. The group also carries the volume-drop stop, iceberg switches and the market blacklist. MoonDoc leaves the unit of `vol_drop_level` undocumented. [Main settings][main] |
| Leverage | `with_leverage` | `fix_lev` is a leverage multiplier, so `7` means 7×. `lev_control` carries the position-limit expression from `trading.auto_lev_control`. The amounts use the market's quote currency. For example, `100 def` is a default amount of 100 for markets without an explicit entry. [Manage Leverage][leverage] |
| OrderRules | `with_order_rules` | `auto_sell_partial` uses percent filled. `trailing_float` adds a percentage to the trailing distance per 1% of price movement. The auto-cancel slider uses seconds or minutes. Use `OrderRulesSettings::auto_cancel_delay` to interpret the encoded value. `dont_buy_new_coins` uses minutes. [Main settings][main] |
| Signals | `with_signals` | `buy_alert_level` and `sell_alert_level` use whole percentages of distance to the order price. The alert flags control whether the sound plays, and the sound fields select a preset. [Main window][window] |
| AutoStart | `with_auto_start` | The local work window projects to minutes since midnight in `work_time_from_min` and `work_time_to_min`. Loss limits are money amounts in quote currency. The lookback and reset intervals use hours, the restart delays use minutes, and `ping_level` uses milliseconds. Trade thresholds count trades. [Autostart][autostart] |
| BTC blink and alarm | `with_btc_blink` | `blink_btc_delta` and `blink_btc_delta_up` use percentage changes in the hourly BTC rate. The alarm sound is a preset. [Autostart][autostart] |
| AutoBuy | `with_auto_buy` | Clipboard and Telegram signal detection. Token-to-keyword distance and message length count words. `x_lower_price` and `x_found_price` use price-offset percentages, and `auto_cancel_lower_buy` uses minutes. [Signal detection rules][autobuy] |
| Special | `with_special` | Engine, logging, and screenshot settings. `auto_delete_logs` uses days, `chart_clean_up_time` uses minutes, and `max_orders` counts orders. `iceberg_step` is a price-step percentage. Screenshot profit thresholds `profit_abs` and `profit_session` are money amounts. `profit_pers`, `time_scale` and `price_scale` use percentages. [System][system], [Engine settings][engine], [Remote settings][remote] |
| Interface | `with_interface` | Main window and chart controls. `pending_orders_spread` is a percentage offset. `pending_orders_spread_h_delta` is a multiplier on the coin's hourly price delta, so `0.2` adds 2 percentage points when the delta is 10%. The order-book zone and Panic Sell opacities use percentages. Width selections are discrete. [Market charts][charts] |
| View | `with_view` | Chart, report, news, theme, and monitor preferences. `chart_candles_tick_opacity` uses an integer percentage. `report_max_lines` counts report rows. MoonDoc leaves the unit of `news_font_size` undocumented. [Candlestick display][candles] |
| Manual, strategy buttons and hotkeys | `with_ignore_strat_sell_price` | Fixed-size presets use quote currency and hotkeys carry platform key codes. This mask writes only `ignore_strat_sell_price`. [Hotkeys][hotkeys], [Main window][window] |
| Gestures | `with_gestures` | Place and move actions use key-and-click selector codes and move-kind selectors. When long and short move bindings are linked, `GestureSettings::move_gesture` gives the effective binding. [Hotkeys][hotkeys] |
| Telegram | `with_telegram` | Signal channels, notification and forwarding settings, and the shared blacklist flag. MoonDoc leaves the wire unit of the message-batch setting `group_delay` undocumented. [Telegram settings][telegram] |
| FavMarkets | `enqueue_fav_market(market, on)` | A market-name list. Read it with `fav_markets_list` or `fav_markets_has`. The queue applies each membership change to the fresh list at send time. [Favorite markets][favorites] |

`FieldMask::RENDERED_SECTIONS` selects General, Leverage, Signals, AutoStart and BTC
blink. When a leverage edit needs a send, the sequence applies the writable fields
from all five areas of the submitted projection to the latest retained base.
Changes to those fields made after the projection was read can be overwritten.
The transport sends the entire snapshot, and the mask also scopes confirmation
to the selected areas.

Manual order sizes, the selected size preset, strategy names, strategy button
assignments, core hotkeys and `use_lev_for_take` are read-only through this writer.
`ProfitState` is a separate read-only report containing profit amounts in quote
currency and trade counts for the trade and hourly loss windows. [Autostart][autostart]

## Transport and write lifecycle

Keep one `SharedConfigSequence` per core. The transport sends a complete
configuration, so two writers using different bases can overwrite one another's
edits even when their masks describe different fields.

Implement `SharedConfigTransport` with these operations. The crate already
implements it for `MoonClient` and re-exports `SharedConfig` and `MoonClientError`
for independent consumers.

- `build_base` returns the latest retained full snapshot with any current
  compact-settings overlay. Return an error until a full base exists. Queued
  edits then wait for a valid base.
- `send_full` hands the complete snapshot to the transport. An `Ok(())` means
  the packet was enqueued. Confirmation requires an observed snapshot.

Project the current base, edit the intended fields, and call
`sequence.enqueue(edit, mask)`. Drive the sequence after enqueueing, after each
new full snapshot, and on a recurring timer. Keep the timer running while an
edit is pending so the sequence can detect an expired echo wait or retry a send
error even when no snapshot arrives. For example, on each snapshot event or timer
tick:

```rust,ignore
if retained_new_full_snapshot {
    sequence.observe_update();
}
sequence.drive(&transport, &core_label, &mut events);
```

The public-API [fake-core test][fake-core] exercises this sequence with an
accepted edit and with a core that keeps its previous values.

| Event | Meaning |
|---|---|
| `Submitted(row)` | The full snapshot was enqueued and is awaiting an echo. The row carries the requested projection and mask. The caller can stamp its own wall-clock time. |
| `Resolved(Confirmed)` | The retained snapshot matches the requested values within the mask. It may already match before any packet is needed. |
| `Resolved(NotApplied(rejection))` | The observed echo differs in one or more requested areas. The sequence can retry the edit while attempts remain. |
| `Resolved(GaveUp)` | The send budget was exhausted and the edit left the queue without a matching snapshot. |
| `Drained` | The queue transitioned to empty. Check the preceding result to distinguish confirmation from give-up. |

`ECHO_TIMEOUT` is 10 seconds. When that wait expires, the sequence can retry
from a fresh base without counting the missing echo as a rejection.
`MAX_ATTEMPTS` is three sends per edit per connection. A transport send error
consumes an attempt and produces no `Submitted` event. `prepare_reconnect` resets
the send budget for queued edits.

[main]: https://moonbot.pro/documentation/settings-button/settings-main-tab?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[leverage]: https://moonbot.pro/documentation/show-markets-button-and-marketstable-window/markets-table-overview?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[window]: https://moonbot.pro/documentation/settings-user-interface-tab/main-window-settings-area?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[autostart]: https://moonbot.pro/documentation/settings-button/settings-autostart-tab?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[autobuy]: https://moonbot.pro/documentation/settings-autobuy-tab/signals-detection-rules-settings-zone?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[system]: https://moonbot.pro/documentation/settings-advanced-tab/system?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[engine]: https://moonbot.pro/documentation/settings-advanced-tab/engine-settings?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[remote]: https://moonbot.pro/documentation/settings-advanced-tab/remote?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[charts]: https://moonbot.pro/documentation/settings-user-interface-tab/markets-charts-settings-area?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[candles]: https://moonbot.pro/documentation/main-terminal-window-with-advanced-settings/order-books-buy-and-sell?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[hotkeys]: https://moonbot.pro/documentation/settings-hotkeys-tab/tabs-section?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[telegram]: https://moonbot.pro/documentation/setting-telegram-tab/setting-telegram-tab?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[favorites]: https://moonbot.pro/documentation/main-terminal-window-with-advanced-settings/buttons-at-the-right-side-of-the-main-toolbar-window-of-the-terminal?utm_source=github&utm_medium=social&utm_campaign=organic&utm_content=moonterminal_settings
[fake-core]: https://github.com/Moonbot-Tech/MoonTerminal/blob/main/crates/moon-core-settings/tests/fake_core.rs
