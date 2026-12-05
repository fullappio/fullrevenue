//! The time-series plot, ported from `apps/dashboard/src/pages/charts/plot.tsx`: hairline grid, mono
//! axis labels, one y axis, 2px lines, columns at most 24px wide, a single series in ink with the
//! current period in gold, validated categorical colours for several series, crosshair and tooltip
//! on hover, the previous period as a dashed line, and the legend.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    pub label: String,
    pub values: Vec<Option<f64>>,
    pub other: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Period {
    pub start: f64,
    pub label: String,
    pub long: String,
    pub incomplete: bool,
}

pub fn series_color(index: usize, other: bool) -> String {
    if other {
        "var(--fg-3)".to_string()
    } else {
        format!("var(--series-{})", index % 5 + 1)
    }
}

/// `stackPeriod`: positives up from zero, negatives down; 100% columns as shares of the absolute total.
fn stack_period(values: &[Option<f64>], percent: bool) -> Vec<Option<(f64, f64)>> {
    let abs: f64 = values
        .iter()
        .map(|value| value.map(f64::abs).unwrap_or(0.0))
        .sum();
    let mut positive = 0.0;
    let mut negative = 0.0;
    values
        .iter()
        .map(|raw| {
            let raw = (*raw)?;
            let value = if percent {
                if abs > 0.0 {
                    raw / abs * 100.0
                } else {
                    0.0
                }
            } else {
                raw
            };
            Some(if value >= 0.0 {
                let from = positive;
                positive += value;
                (from, positive)
            } else {
                let from = negative;
                negative += value;
                (negative, from)
            })
        })
        .collect()
}

/// The plot (`Plot` in `plot.tsx`).
#[component]
pub fn Plot(
    periods: Vec<Period>,
    series: Vec<Series>,
    kind: String,
    #[prop(default = false)] integer: bool,
    format: Callback<Option<f64>, String>,
    format_tick: Callback<f64, String>,
    aria_label: String,
    compare: Option<Vec<Option<f64>>>,
    #[prop(default = false)] can_select: bool,
    #[prop(optional)] on_add: Option<Callback<(usize, usize)>>,
) -> impl IntoView {
    let container = NodeRef::<html::Div>::new();
    let width = RwSignal::new(800.0_f64);
    let hover = RwSignal::new(None::<usize>);
    let selection = RwSignal::new(None::<(usize, usize)>);
    let anchor = RwSignal::new(None::<usize>);

    // The plot draws at the width of its box, like React's ResizeObserver.
    {
        Effect::new(move |_| {
            let measure = move || {
                if let Some(element) = container.get_untracked() {
                    let measured = element.get_bounding_client_rect().width();
                    if measured >= 280.0 {
                        width.set(measured.floor().max(280.0));
                    }
                }
            };
            measure();
            let handle = window_event_listener(leptos::ev::resize, move |_| measure());
            on_cleanup(move || handle.remove());
        });
    }

    let n = periods.len();
    let stacked = matches!(
        kind.as_str(),
        "stacked_area" | "stacked_column" | "percent_column"
    );
    let percent = kind == "percent_column";
    let single = series.len() == 1;

    let on_key = move |event: web_sys::KeyboardEvent| match event.key().as_str() {
        "ArrowRight" => {
            event.prevent_default();
            hover.update(|current| {
                *current = Some(
                    current
                        .map(|index| (index + 1).min(n.saturating_sub(1)))
                        .unwrap_or(0),
                )
            });
        }
        "ArrowLeft" => {
            event.prevent_default();
            hover.update(|current| {
                *current = Some(
                    current
                        .map(|index| index.saturating_sub(1))
                        .unwrap_or(n.saturating_sub(1)),
                )
            });
        }
        "Escape" => {
            hover.set(None);
            selection.set(None);
            anchor.set(None);
        }
        _ => {}
    };

    let pointer_count = periods.len();
    let pointer_move = move |event: web_sys::PointerEvent| {
        let width_value = width.get_untracked();
        let count = pointer_count;
        if count == 0 {
            return;
        }
        let left = event
            .current_target()
            .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
            .map(|element| element.get_bounding_client_rect().left())
            .unwrap_or(0.0);
        let band = (width_value - 64.0 - 16.0) / count.max(1) as f64;
        let index = (((event.client_x() as f64 - left - 64.0) / band).floor() as i64)
            .clamp(0, count as i64 - 1) as usize;
        hover.set(Some(index));
    };
    let pointer_leave = move |_| hover.set(None);
    let pointer_down = move |event: web_sys::PointerEvent| {
        if !can_select || event.button() != 0 {
            return;
        }
        let Some(index) = hover.get_untracked() else {
            return;
        };
        if event.shift_key() {
            if let Some(from) = anchor.get_untracked() {
                selection.set(Some((from.min(index), from.max(index))));
                return;
            }
        }
        anchor.set(Some(index));
        selection.set(Some((index, index)));
    };
    let add_annotation = move |_| {
        if let (Some((from, to)), Some(callback)) = (selection.get_untracked(), on_add) {
            callback.run((from, to));
            selection.set(None);
            anchor.set(None);
        }
    };

    let can_select_class = if can_select {
        "plot can-select"
    } else {
        "plot"
    };
    let periods_for_view = periods.clone();

    view! {
        <div
            class=can_select_class
            node_ref=container
            tabindex="0"
            role="group"
            aria-roledescription="chart"
            aria-label=aria_label
            on:keydown=on_key
            on:blur=move |event: web_sys::FocusEvent| {
                let still_inside = event
                    .current_target()
                    .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                    .zip(event.related_target())
                    .map(|(element, related)| element.contains(Some(related.unchecked_ref::<web_sys::Node>())))
                    .unwrap_or(false);
                if !still_inside {
                    hover.set(None);
                }
            }
        >
            {move || {
                let width = width.get();
                let height = 300.0_f64;
                let left = 64.0_f64;
                let right = 16.0_f64;
                let top = 14.0_f64;
                let bottom = 30.0_f64;
                let plot_width = width - left - right;
                let plot_height = height - top - bottom;
                let n = periods_for_view.len().max(1);
                let band = plot_width / n as f64;

                let stacks = stacked.then(|| {
                    (0..periods_for_view.len())
                        .map(|index| stack_period(&series.iter().map(|line| line.values.get(index).copied().flatten()).collect::<Vec<_>>(), percent))
                        .collect::<Vec<_>>()
                });

                let mut low = 0.0_f64;
                let mut high = 0.0_f64;
                for index in 0..periods_for_view.len() {
                    if let Some(stacks) = &stacks {
                        for (from, to) in stacks[index].iter().flatten() {
                            low = low.min(*from).min(*to);
                            high = high.max(*from).max(*to);
                        }
                    } else {
                        for line in &series {
                            if let Some(value) = line.values.get(index).copied().flatten() {
                                high = high.max(value);
                                low = low.min(value);
                            }
                        }
                    }
                    if !percent {
                        if let Some(values) = compare.as_ref() {
                            if let Some(Some(value)) = values.get(index).copied() {
                                high = high.max(value);
                                low = low.min(value);
                            }
                        }
                    }
                }
                let ticks = super::chart_defs::nice_ticks(low, high, 4, integer && !percent);
                let first = ticks.first().copied().unwrap_or(0.0);
                let last = ticks.last().copied().unwrap_or(1.0);
                let span = if (last - first) == 0.0 { 1.0 } else { last - first };
                let y = move |value: f64| top + plot_height - ((value - first) / span) * plot_height;
                let center = move |index: usize| left + band * index as f64 + band / 2.0;

                let bar_width = 2.0_f64.max(24.0_f64.min(band * 0.62 / if kind == "column" && !single { series.len() as f64 } else { 1.0 }));
                let every = (n as f64 / (plot_width / 92.0).floor().max(2.0)).ceil().max(1.0) as usize;

                let mut marks: Vec<AnyView> = Vec::new();
                if kind == "line" {
                    for (index, line) in series.iter().enumerate() {
                        let color = if single { "var(--fg)".to_string() } else { series_color(index, line.other) };
                        let mut solid = String::new();
                        let mut dashed = String::new();
                        let mut current = String::new();
                        let mut previous: Option<(f64, f64)> = None;
                        for (position, value) in line.values.iter().enumerate() {
                            let Some(value) = value else {
                                previous = None;
                                continue;
                            };
                            let point = (center(position), y(*value));
                            if let Some(previous) = previous {
                                let segment = format!("M{:.1} {:.1}L{:.1} {:.1}", previous.0, previous.1, point.0, point.1);
                                if !periods_for_view[position].incomplete {
                                    solid.push_str(&segment);
                                } else if single && position == n - 1 {
                                    current.push_str(&segment);
                                } else {
                                    dashed.push_str(&segment);
                                }
                            }
                            previous = Some(point);
                        }
                        marks.push(view! { <path d=solid fill="none" stroke=color.clone() stroke-width="2" stroke-linejoin="round" stroke-linecap="round"></path> }.into_any());
                        if !dashed.is_empty() {
                            marks.push(view! { <path d=dashed fill="none" stroke=color.clone() stroke-width="2" stroke-dasharray="4 4"></path> }.into_any());
                        }
                        if !current.is_empty() {
                            marks.push(view! { <path d=current fill="none" stroke="var(--accent)" stroke-width="2" stroke-dasharray="4 4"></path> }.into_any());
                        }
                        if n == 1 || line.values.iter().filter(|value| value.is_some()).count() == 1 {
                            for (position, value) in line.values.iter().enumerate() {
                                if let Some(value) = value {
                                    let x = center(position) - 4.0;
                                    let yy = y(*value) - 4.0;
                                    marks.push(view! { <rect x=x y=yy width="8" height="8" fill=color.clone() stroke="var(--panel)" stroke-width="2"></rect> }.into_any());
                                }
                            }
                        }
                        if single {
                            if let Some(Some(value)) = line.values.last() {
                                let x = center(n - 1) - 4.0;
                                let yy = y(*value) - 4.0;
                                marks.push(view! { <rect x=x y=yy width="8" height="8" fill="var(--accent)" stroke="var(--panel)" stroke-width="2"></rect> }.into_any());
                            }
                        }
                    }
                } else if kind == "stacked_area" {
                    if let Some(stacks) = &stacks {
                        for (index, line) in series.iter().enumerate() {
                            let edge = |position: usize| -> (f64, f64) {
                                stacks
                                    .get(position)
                                    .and_then(|ranges| ranges.get(index).copied().flatten())
                                    .unwrap_or_else(|| {
                                        let below = stacks
                                            .get(position)
                                            .map(|ranges| ranges.iter().take(index).rev().find_map(|range| range.map(|r| r.1)).unwrap_or(0.0))
                                            .unwrap_or(0.0);
                                        (below, below)
                                    })
                            };
                            let mut path = String::new();
                            let mut bottom_points = Vec::new();
                            for position in 0..periods_for_view.len() {
                                let (from, to) = edge(position);
                                path.push_str(&format!("{}{:.1} {:.1}", if position == 0 { "M" } else { "L" }, center(position), y(to)));
                                bottom_points.push(format!("{:.1} {:.1}", center(position), y(from)));
                            }
                            bottom_points.reverse();
                            if !bottom_points.is_empty() {
                                path.push('L');
                                path.push_str(&bottom_points.join("L"));
                            }
                            path.push('Z');
                            marks.push(view! {
                                <path d=path fill=series_color(index, line.other) fill-opacity="0.85" stroke="var(--panel)" stroke-width="1" data-testid="area"></path>
                            }.into_any());
                        }
                    }
                } else {
                    for (position, period) in periods_for_view.iter().enumerate() {
                        if stacked || single {
                            let ranges = stacks
                                .as_ref()
                                .map(|stacks| stacks[position].clone())
                                .unwrap_or_else(|| stack_period(&series.iter().map(|line| line.values.get(position).copied().flatten()).collect::<Vec<_>>(), false));
                            for (index, line) in series.iter().enumerate() {
                                let Some((from, to)) = ranges.get(index).copied().flatten() else { continue };
                                if from == to {
                                    continue;
                                }
                                let top_ = y(from).min(y(to));
                                let height_ = (y(from) - y(to)).abs();
                                let gap = if series.len() > 1 && height_ > 3.0 { 1.0 } else { 0.0 };
                                let current = position == n - 1 && period.incomplete;
                                let color = if single {
                                    if current { "var(--accent)".to_string() } else { "var(--fg)".to_string() }
                                } else {
                                    series_color(index, line.other)
                                };
                                let opacity = if period.incomplete && !(single && current) { "0.55" } else { "1" };
                                let x = center(position) - bar_width / 2.0;
                                marks.push(view! {
                                    <rect x=x y=top_ + gap width=bar_width height=(height_ - 2.0 * gap).max(0.0) fill=color opacity=opacity></rect>
                                }.into_any());
                            }
                        } else {
                            for (index, line) in series.iter().enumerate() {
                                let Some(value) = line.values.get(position).copied().flatten() else { continue };
                                let zero = y(0.0);
                                let x = center(position) - (bar_width * series.len() as f64 + 2.0 * (series.len().saturating_sub(1)) as f64) / 2.0
                                    + index as f64 * (bar_width + 2.0);
                                let opacity = if period.incomplete { "0.55" } else { "1" };
                                marks.push(view! {
                                    <rect x=x y=zero.min(y(value)) width=bar_width height=(zero - y(value)).abs() fill=series_color(index, line.other) opacity=opacity></rect>
                                }.into_any());
                            }
                        }
                    }
                }

                if let Some(compare) = compare.as_ref().filter(|_| !percent) {
                    let mut path = String::new();
                    let mut previous = false;
                    for (index, value) in compare.iter().take(n).enumerate() {
                        let Some(value) = value else {
                            previous = false;
                            continue;
                        };
                        path.push_str(&format!("{}{:.1} {:.1}", if previous { "L" } else { "M" }, center(index), y(*value)));
                        previous = true;
                    }
                    if !path.is_empty() {
                        marks.insert(
                            0,
                            view! {
                                <path d=path fill="none" stroke="var(--fg-3)" stroke-width="1.5" stroke-dasharray="5 4" data-testid="compare-line"></path>
                            }
                            .into_any(),
                        );
                    }
                }

                let tick_marks = ticks
                    .iter()
                    .map(|tick| {
                        let value = *tick;
                        let yy = y(value);
                        let label = if percent { format!("{}%", trim_number(value, 1)) } else { format_tick.run(value) };
                        view! {
                            <g>
                                <line x1=left x2=width - right y1=yy y2=yy stroke=if value == 0.0 { "var(--border)" } else { "var(--border-2)" } stroke-width="1"></line>
                                <text x=left - 10.0 y=yy dy="0.32em" text-anchor="end" class="ax">{label}</text>
                            </g>
                        }
                    })
                    .collect_view();

                let x_labels = periods_for_view
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index == n - 1 || (*index % every == 0 && n - 1 - *index >= every / 2))
                    .map(|(index, period)| view! { <text x=center(index) y=height - 10.0 text-anchor="middle" class="ax">{period.label.clone()}</text> })
                    .collect_view();

                let hovered = hover.get();
                let crosshair = hovered.map(|index| {
                    let x = center(index);
                    view! { <line x1=x x2=x y1=top y2=top + plot_height stroke="var(--fg-3)" stroke-width="1"></line> }
                });

                let tooltip = hovered.and_then(|index| periods_for_view.get(index).map(|period| (index, period.clone()))).map(|(index, period)| {
                    let x = (center(index) + 12.0).max(8.0).min(width - 220.0);
                    let rows = series
                        .iter()
                        .enumerate()
                        .map(|(series_index, line)| {
                            let color = if single { "var(--fg)".to_string() } else { series_color(series_index, line.other) };
                            view! {
                                <div class="tip-r">
                                    <i style=format!("background:{color}")></i>
                                    <b>{format.run(line.values.get(index).copied().flatten())}</b>
                                    <span>{line.label.clone()}</span>
                                </div>
                            }
                        })
                        .collect_view();
                    let compare_row = compare.as_ref().filter(|_| !percent).map(|values| {
                        view! {
                            <div class="tip-r">
                                <i style="background:transparent;border:1px dashed var(--fg-3)"></i>
                                <b>{format.run(values.get(index).copied().flatten())}</b>
                                <span>"Previous period"</span>
                            </div>
                        }
                    });
                    view! {
                        <div class="tip" role="status" style=format!("left:{x}px;top:10px")>
                            <div class="tip-h">
                                {period.long.clone()}
                                {period.incomplete.then(|| view! { <span>" · incomplete"</span> })}
                            </div>
                            {rows}
                            {compare_row}
                        </div>
                    }
                });

                let selected = selection.get().filter(|(_, to)| *to < n);
                let selection_rect = selected.map(|(from, to)| {
                    let x = center(from) - band / 2.0;
                    let selected_width = band * (to - from + 1) as f64;
                    view! { <rect x=x y=top width=selected_width height=plot_height fill="var(--active)" data-testid="selection"></rect> }
                });
                let add_button = selected.map(|(from, to)| {
                    let label = if from == to {
                        periods_for_view.get(from).map(|period| period.long.clone()).unwrap_or_default()
                    } else {
                        format!(
                            "{} – {}",
                            periods_for_view.get(from).map(|period| period.long.clone()).unwrap_or_default(),
                            periods_for_view.get(to).map(|period| period.long.clone()).unwrap_or_default()
                        )
                    };
                    let button_left = ((center(from) + center(to)) / 2.0 - 14.0).max(4.0).min(width - 32.0);
                    view! {
                        <div class="plot-add" style=format!("left:{button_left}px")>
                            <button type="button" class="ib" aria-label=format!("Add annotation for {label}") title=format!("Add annotation for {label}") on:click=add_annotation>"+"</button>
                        </div>
                    }
                });

                view! {
                    <svg width=width height=height viewBox=format!("0 0 {width} {height}")>
                        {selection_rect}
                        {tick_marks}
                        {x_labels}
                        {crosshair}
                        {marks}
                        <rect
                            x=left
                            y=top
                            width=plot_width
                            height=plot_height
                            fill="transparent"
                            data-testid="plot-area"
                            on:pointermove=pointer_move
                            on:pointerleave=pointer_leave
                            on:pointerdown=pointer_down
                        ></rect>
                    </svg>
                    {tooltip}
                    {add_button}
                }
            }}
        </div>
    }
}

fn trim_number(value: f64, digits: usize) -> String {
    let text = format!("{value:.digits$}");
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}

/// The legend of a chart with several series.
#[component]
pub fn Legend(series: Vec<Series>) -> impl IntoView {
    if series.len() < 2 {
        return ().into_any();
    }
    view! {
        <ul class="legend" aria-label="Legend">
            {series
                .iter()
                .enumerate()
                .map(|(index, line)| {
                    view! {
                        <li><i style=format!("background:{}", series_color(index, line.other))></i>{line.label.clone()}</li>
                    }
                })
                .collect_view()}
        </ul>
    }
    .into_any()
}
