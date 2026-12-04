// crates/features-courses/src/erp_finance.rs
//! AulaLite ERP — finance (fee structures, invoices, payments, expenses).
//!
//! DTO mirrors track `crates/backend/src/handlers/erp_finance.rs`. Money
//! crosses the wire as `NUMERIC` — serialized as a JSON string *or* number —
//! so every money field uses the lenient `de_money_str` deserializer into a
//! display-ready `String`. Pure `money_display` keeps table cells honest when
//! the backend sends an unexpected shape.

use crate::api::{fetch_json, use_api, ApiContext, ApiError};
use design_system::kinetics_ui::{
    BarChart, ChartSeries, DataTable, DataTableColumn, DataTableRow, MetricCard, MetricTone,
};
use design_system::{Button, ButtonSize, ButtonVariant, Card, EmptyState, Input, SkeletonLine};
use dioxus::prelude::*;

/// Lenient money deserializer: accepts `"1200.50"`, `1200.50`, or `1200`.
fn de_money_str<'de, D>(d: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};
    struct V;
    impl Visitor<'_> for V {
        type Value = String;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a decimal amount as string or number")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            Ok(v.trim().to_string())
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
            Ok(v.to_string())
        }
    }
    d.deserialize_any(V)
}

fn default_money() -> String {
    "0".to_string()
}

// ---------------------------------------------------------------------------
// DTO mirrors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FeeStructureDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub academic_year_id: Option<String>,
    #[serde(default)]
    pub program_id: Option<String>,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub currency: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FeeComponentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub fee_structure_id: String,
    #[serde(default)]
    pub name: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub amount: String,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default)]
    pub refundable: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FeeDiscountDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub value: String,
    #[serde(default)]
    pub scholarship: bool,
    #[serde(default)]
    pub criteria: serde_json::Value,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct InvoiceDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub fee_structure_id: Option<String>,
    #[serde(default)]
    pub invoice_no: String,
    #[serde(default)]
    pub student_profile_id: String,
    #[serde(default)]
    pub academic_year_id: Option<String>,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub total: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub discount_total: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub tax_total: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub payable: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub paid: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub balance: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub due_on: Option<String>,
    #[serde(default)]
    pub issued_at: Option<String>,
    #[serde(default)]
    pub cancelled_at: Option<String>,
    #[serde(default)]
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct InvoiceLineDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub invoice_id: String,
    #[serde(default)]
    pub component_name: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub amount: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub discount: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct PaymentDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub invoice_id: String,
    #[serde(default)]
    pub receipt_no: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub amount: String,
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub reference: Option<String>,
    #[serde(default)]
    pub received_by: Option<String>,
    #[serde(default)]
    pub received_at: String,
    #[serde(default)]
    pub status: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct InvoiceDetailDto {
    #[serde(default)]
    pub invoice: Option<InvoiceDto>,
    #[serde(default)]
    pub lines: Vec<InvoiceLineDto>,
    #[serde(default)]
    pub payments: Vec<PaymentDto>,
}

impl Default for InvoiceDto {
    fn default() -> Self {
        serde_json::from_value(serde_json::json!({})).unwrap()
    }
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct ExpenseDto {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub campus_id: Option<String>,
    #[serde(default)]
    pub head: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub amount: String,
    #[serde(default)]
    pub spent_on: String,
    #[serde(default)]
    pub vendor: Option<String>,
    #[serde(default)]
    pub bill_no: Option<String>,
    #[serde(default)]
    pub approved_by: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub created_at: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct MonthBucketDto {
    #[serde(default)]
    pub month: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub collected: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub expenses: String,
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq)]
pub struct FinanceSummaryDto {
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub collected: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub due: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub overdue: String,
    #[serde(deserialize_with = "de_money_str", default = "default_money")]
    pub expenses: String,
    #[serde(default)]
    pub by_month: Vec<MonthBucketDto>,
}

// ---------------------------------------------------------------------------
// Fetch helpers
// ---------------------------------------------------------------------------

fn page(limit: i64, offset: i64) -> String {
    format!("limit={limit}&offset={offset}")
}

/// Percent-encode a query value (tiny, no new dep).
pub fn q(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for b in v.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Client-side YYYY-MM-DD check for inline validation.
pub fn is_valid_ymd(s: &str) -> bool {
    chrono::NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").is_ok()
}

/// Header line for an invoice detail: no, status, payable, balance, due.
pub fn invoice_header_text(inv: &InvoiceDto) -> String {
    format!(
        "{} · {} · payable {} · balance {} · due {}",
        inv.invoice_no,
        inv.status,
        inv.payable,
        inv.balance,
        inv.due_on.clone().unwrap_or_else(|| "—".to_string())
    )
}

pub async fn list_fee_structures(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<FeeStructureDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/fee-structures?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateStructureBody<'a> {
    pub name: &'a str,
}

pub async fn create_fee_structure(
    cx: &ApiContext,
    name: &str,
) -> Result<FeeStructureDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        "/v1/fee-structures",
        Some(&CreateStructureBody { name }),
    )
    .await
}

pub async fn list_structure_components(
    cx: &ApiContext,
    structure_id: &str,
) -> Result<Vec<FeeComponentDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/fee-structures/{structure_id}/components"),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateComponentBody<'a> {
    pub name: &'a str,
    pub amount: &'a str,
}

pub async fn create_component(
    cx: &ApiContext,
    structure_id: &str,
    name: &str,
    amount: &str,
) -> Result<FeeComponentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/fee-structures/{structure_id}/components"),
        Some(&CreateComponentBody { name, amount }),
    )
    .await
}

pub async fn list_invoices(
    cx: &ApiContext,
    status: Option<&str>,
    overdue: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<InvoiceDto>, ApiError> {
    let mut qstr = page(limit, offset);
    if let Some(s) = status.filter(|s| !s.is_empty()) {
        qstr.push_str(&format!("&status={}", q(s)));
    }
    if overdue {
        qstr.push_str("&overdue=true");
    }
    fetch_json(cx, "GET", &format!("/v1/invoices?{qstr}"), None::<&()>).await
}

pub async fn get_invoice(cx: &ApiContext, id: &str) -> Result<InvoiceDetailDto, ApiError> {
    fetch_json(cx, "GET", &format!("/v1/invoices/{id}"), None::<&()>).await
}

#[derive(serde::Serialize)]
pub struct RecordPaymentBody<'a> {
    pub amount: &'a str,
    pub method: &'a str,
}

pub async fn record_payment(
    cx: &ApiContext,
    invoice_id: &str,
    amount: &str,
    method: &str,
) -> Result<PaymentDto, ApiError> {
    fetch_json(
        cx,
        "POST",
        &format!("/v1/invoices/{invoice_id}/payments"),
        Some(&RecordPaymentBody { amount, method }),
    )
    .await
}

#[derive(serde::Serialize)]
pub struct GenerateInvoicesBody<'a> {
    pub fee_structure_id: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub program_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub academic_year_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
}

pub async fn generate_invoices(
    cx: &ApiContext,
    fee_structure_id: &str,
    batch_id: Option<&str>,
    program_id: Option<&str>,
    academic_year_id: Option<&str>,
    draft: bool,
) -> Result<serde_json::Value, ApiError> {
    let body = GenerateInvoicesBody {
        fee_structure_id,
        batch_id: batch_id.filter(|s| !s.is_empty()),
        program_id: program_id.filter(|s| !s.is_empty()),
        academic_year_id: academic_year_id.filter(|s| !s.is_empty()),
        draft: if draft { Some(true) } else { None },
    };
    fetch_json(cx, "POST", "/v1/invoices/generate", Some(&body)).await
}

pub async fn list_expenses(
    cx: &ApiContext,
    limit: i64,
    offset: i64,
) -> Result<Vec<ExpenseDto>, ApiError> {
    fetch_json(
        cx,
        "GET",
        &format!("/v1/expenses?{}", page(limit, offset)),
        None::<&()>,
    )
    .await
}

#[derive(serde::Serialize)]
pub struct CreateExpenseBody<'a> {
    pub head: &'a str,
    pub amount: &'a str,
    pub spent_on: &'a str,
}

pub async fn create_expense(
    cx: &ApiContext,
    body: &CreateExpenseBody<'_>,
) -> Result<ExpenseDto, ApiError> {
    fetch_json(cx, "POST", "/v1/expenses", Some(body)).await
}

pub async fn finance_summary(cx: &ApiContext) -> Result<FinanceSummaryDto, ApiError> {
    fetch_json(cx, "GET", "/v1/finance/summary", None::<&()>).await
}

// ---------------------------------------------------------------------------
// Pure helpers (SSR-testable)
// ---------------------------------------------------------------------------

/// Parse a money string to f64 for chart scaling; garbage → 0.0.
pub fn money_f64(raw: &str) -> f64 {
    raw.trim().parse::<f64>().unwrap_or(0.0)
}

pub fn invoice_table_rows(items: &[InvoiceDto]) -> Vec<DataTableRow> {
    items
        .iter()
        .map(|i| {
            DataTableRow::new(
                i.id.clone(),
                vec![
                    i.invoice_no.clone(),
                    i.payable.clone(),
                    i.paid.clone(),
                    i.balance.clone(),
                    i.status.clone(),
                ],
            )
        })
        .collect()
}

/// Summary KPI tiles. Pure so it's SSR-testable.
pub fn finance_kpis(summary: &FinanceSummaryDto) -> Element {
    rsx! {
        div { class: "admin-analytics-grid",
            MetricCard {
                label: "Collected".to_string(),
                value: summary.collected.clone(),
                tone: MetricTone::Success,
            }
            MetricCard {
                label: "Due".to_string(),
                value: summary.due.clone(),
                delta: format!("{} overdue", summary.overdue),
                tone: MetricTone::Warning,
            }
            MetricCard {
                label: "Expenses".to_string(),
                value: summary.expenses.clone(),
                tone: MetricTone::Neutral,
            }
        }
    }
}

/// Monthly collected-vs-expenses bars. Empty state when there is no data.
pub fn finance_monthly_chart(months: &[MonthBucketDto]) -> Element {
    if months.is_empty() {
        return rsx! {
            p { class: "muted", "Monthly trends appear once payments and expenses are recorded." }
        };
    }
    let series = vec![
        ChartSeries::new(
            "Collected",
            months
                .iter()
                .map(|m| money_f64(&m.collected) as f32)
                .collect(),
        ),
        ChartSeries::new(
            "Expenses",
            months
                .iter()
                .map(|m| money_f64(&m.expenses) as f32)
                .collect(),
        ),
    ];
    let x_labels: Vec<String> = months.iter().map(|m| m.month.clone()).collect();
    rsx! {
        BarChart {
            label: "Collected vs expenses by month".to_string(),
            series,
            x_labels,
        }
    }
}

// ---------------------------------------------------------------------------
// Panel
// ---------------------------------------------------------------------------

/// Finance hub: KPI rollup + structures + invoices (filter/pager/detail) +
/// record-payment + expenses + gated create forms.
#[component]
pub fn FinancePanel(can_write: bool) -> Element {
    let cx = use_api();
    let mut offset = use_signal(|| 0i64);
    let limit = 20i64;
    let mut status = use_signal(String::new);
    let mut overdue_only = use_signal(|| false);
    let mut msg = use_signal(|| None::<String>);
    let mut structure_name = use_signal(String::new);
    let mut selected_structure = use_signal(String::new);
    let mut component_name = use_signal(String::new);
    let mut component_amount = use_signal(String::new);
    let mut expense_head = use_signal(String::new);
    let mut expense_amount = use_signal(String::new);
    let mut expense_on = use_signal(String::new);
    let mut invoice_id = use_signal(String::new);
    let mut applied_invoice_id = use_signal(String::new);
    let mut pay_amount = use_signal(String::new);
    let mut gen_batch = use_signal(String::new);
    let mut gen_program = use_signal(String::new);
    let mut gen_year = use_signal(String::new);
    let mut gen_draft = use_signal(|| false);

    let summary = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { finance_summary(&cx).await }
        }
    });
    let structures = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_fee_structures(&cx, 50, 0).await }
        }
    });
    let structures_handle = structures;
    let components = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            // Read inside the closure so picking another structure re-runs it.
            let sid = selected_structure();
            async move {
                let sid = sid.trim().to_string();
                if sid.is_empty() {
                    None
                } else {
                    Some(list_structure_components(&cx, &sid).await)
                }
            }
        }
    });
    let components_handle = components;
    let invoices = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let (o, st, od) = (offset(), status(), overdue_only());
            let st = st.clone();
            async move {
                let filter = if st.is_empty() {
                    None
                } else {
                    Some(st.as_str())
                };
                // Fetch one extra row to fix the has_more off-by-one.
                list_invoices(&cx, filter, od, limit + 1, o).await
            }
        }
    });
    let invoices_handle = invoices;
    // Perf: memoize the biggest row build (invoices). Pure helper stays
    // outside rsx; memo recomputes only when the resource value changes.
    let invoice_rows_memo = use_memo({
        let invoices = invoices;
        move || match &*invoices.read() {
            Some(Ok(items)) => {
                let page: Vec<InvoiceDto> = items.iter().take(limit as usize).cloned().collect();
                invoice_table_rows(&page)
            }
            _ => vec![],
        }
    });
    let expenses = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            async move { list_expenses(&cx, 50, 0).await }
        }
    });
    let expenses_handle = expenses;
    let detail = use_resource({
        let cx = cx.clone();
        move || {
            let cx = cx.clone();
            let id = applied_invoice_id();
            let id = id.trim().to_string();
            async move {
                if id.len() < 8 {
                    None
                } else {
                    Some(get_invoice(&cx, &id).await)
                }
            }
        }
    });
    let detail_handle = detail;
    let summary_handle = summary;

    let summary_body: Element = match &*summary.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load finance summary: {e}" } },
        Some(Ok(s)) => rsx! {
            {finance_kpis(s)}
            {finance_monthly_chart(&s.by_month)}
        },
    };

    let structures_body: Element = match &*structures.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load fee structures: {e}" } },
        Some(Ok(items)) if items.is_empty() => rsx! {
            EmptyState {
                title: "No fee structures".to_string(),
                description: "Create a fee structure, then add components to it.".to_string(),
            }
        },
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("name", "Structure"),
                    DataTableColumn::new("currency", "Currency"),
                    DataTableColumn::new("status", "Status"),
                ],
                rows: items
                    .iter()
                    .map(|s| {
                        DataTableRow::new(
                            s.id.clone(),
                            vec![
                                s.name.clone(),
                                s.currency.clone(),
                                if s.active { "Active".to_string() } else { "Inactive".to_string() },
                            ],
                        )
                    })
                    .collect(),
                caption: "Fee structures".to_string(),
            }
            p { class: "muted", "Showing first 50 fee structures." }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: gen_batch(),
                        placeholder: "Batch id (scope, optional)".to_string(),
                        on_input: move |v| gen_batch.set(v),
                    }
                    Input {
                        value: gen_program(),
                        placeholder: "Program id (scope, optional)".to_string(),
                        on_input: move |v| gen_program.set(v),
                    }
                    Input {
                        value: gen_year(),
                        placeholder: "Academic year id (scope, optional)".to_string(),
                        on_input: move |v| gen_year.set(v),
                    }
                    label {
                        input {
                            r#type: "checkbox",
                            checked: gen_draft(),
                            onchange: move |evt| gen_draft.set(evt.checked()),
                        }
                        " Draft only"
                    }
                }
                div { class: "erp-inline-actions",
                    for s in items {
                        span { key: "{s.id}",
                            Button {
                                label: format!("Generate invoices: {}", s.name),
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Sm,
                                on_click: {
                                    let cx = cx.clone();
                                    let id = s.id.clone();
                                    let invoices_handle = invoices_handle;
                                    move |_| {
                                        let cx = cx.clone();
                                        let id = id.clone();
                                        let mut invoices_handle = invoices_handle;
                                        let mut summary_handle = summary_handle;
                                        let (b, p, y, d) = (gen_batch().trim().to_string(), gen_program().trim().to_string(), gen_year().trim().to_string(), gen_draft());
                                        spawn(async move {
                                            let bb = if b.is_empty() { None } else { Some(b.as_str()) };
                                            let pp = if p.is_empty() { None } else { Some(p.as_str()) };
                                            let yy = if y.is_empty() { None } else { Some(y.as_str()) };
                                            match generate_invoices(&cx, &id, bb, pp, yy, d).await {
                                                Ok(_) => {
                                                    invoices_handle.restart();
                                                    summary_handle.restart();
                                                }
                                                Err(e) => msg.set(Some(format!("Generate failed: {e}"))),
                                            }
                                        });
                                    }
                                },
                            }
                        }
                    }
                }
            }
        },
    };

    let components_body: Element = match &*components.read() {
        None => rsx! { SkeletonLine { width: "50%".to_string() } },
        Some(None) => rsx! {
            p { class: "muted", "Pick a fee structure to see and edit its line items." }
        },
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load components: {e}" } },
        Some(Some(Ok(items))) if items.is_empty() => rsx! {
            EmptyState {
                title: "No line items".to_string(),
                description: "Add at least one component — invoice generation rejects a structure with none.".to_string(),
            }
        },
        Some(Some(Ok(items))) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("name", "Component"),
                    DataTableColumn::new("amount", "Amount"),
                    DataTableColumn::new("due", "Due on"),
                ],
                rows: items
                    .iter()
                    .map(|c| {
                        DataTableRow::new(
                            c.id.clone(),
                            vec![
                                c.name.clone(),
                                c.amount.clone(),
                                c.due_on.clone().unwrap_or_else(|| "—".to_string()),
                            ],
                        )
                    })
                    .collect(),
                caption: "Fee components".to_string(),
            }
        },
    };

    let structure_options: Vec<(String, String)> = match &*structures.read() {
        Some(Ok(items)) => items
            .iter()
            .map(|s| (s.id.clone(), s.name.clone()))
            .collect(),
        _ => Vec::new(),
    };
    let selected_structure_value = selected_structure();
    let component_amount_invalid =
        !component_amount().trim().is_empty() && component_amount().trim().parse::<f64>().is_err();

    let status_filter = status();
    let invoices_body: Element = match &*invoices.read() {
        None => rsx! { SkeletonLine { width: "65%".to_string() } },
        Some(Err(e)) => rsx! { p { class: "error", "Couldn't load invoices: {e}" } },
        Some(Ok(items)) if items.is_empty() && offset() == 0 => rsx! {
            EmptyState {
                title: "No invoices".to_string(),
                description: "Generate invoices from a fee structure to start billing.".to_string(),
            }
        },
        Some(Ok(items)) => {
            let has_more = items.len() as i64 > limit;
            let rows = invoice_rows_memo();
            rsx! {
                DataTable {
                    columns: vec![
                        DataTableColumn::new("no", "Invoice"),
                        DataTableColumn::new("payable", "Payable"),
                        DataTableColumn::new("paid", "Paid"),
                        DataTableColumn::new("balance", "Balance"),
                        DataTableColumn::new("status", "Status"),
                    ],
                    rows,
                    caption: "Invoices".to_string(),
                }
                div { class: "erp-pager",
                    Button {
                        label: "← Prev".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: offset() == 0,
                        on_click: move |_| offset.set((offset() - limit).max(0)),
                    }
                    span { class: "muted", "Offset {offset()}" }
                    Button {
                        label: "Next →".to_string(),
                        variant: ButtonVariant::Secondary,
                        size: ButtonSize::Sm,
                        disabled: !has_more,
                        on_click: move |_| offset.set(offset() + limit),
                    }
                }
            }
        }
    };

    let expenses_body: Element = match &*expenses.read() {
        None => rsx! { SkeletonLine { width: "60%".to_string() } },
        Some(Err(e)) => rsx! {
            div { class: "system-state system-state--error",
                "Couldn't load expenses: {e}" }
        },
        Some(Ok(items)) if items.is_empty() => {
            rsx! {
                EmptyState {
                    title: "No expenses yet".to_string(),
                    description: "No expenses recorded.".to_string(),
                }
            }
        }
        Some(Ok(items)) => rsx! {
            DataTable {
                columns: vec![
                    DataTableColumn::new("head", "Head"),
                    DataTableColumn::new("amount", "Amount"),
                    DataTableColumn::new("on", "Spent on"),
                    DataTableColumn::new("vendor", "Vendor"),
                ],
                rows: items
                    .iter()
                    .map(|e| {
                        DataTableRow::new(
                            e.id.clone(),
                            vec![
                                e.head.clone(),
                                e.amount.clone(),
                                e.spent_on.clone(),
                                e.vendor.clone().unwrap_or_else(|| "—".to_string()),
                            ],
                        )
                    })
                    .collect(),
                caption: "Expenses".to_string(),
            }
            p { class: "muted", "Showing first 50 expenses." }
        },
    };

    let detail_body: Element = match &*detail.read() {
        Some(Some(Ok(d))) => match &d.invoice {
            None => rsx! {
                div { class: "system-state system-state--error", "invoice missing" }
            },
            Some(inv) => {
                let line_rows: Vec<DataTableRow> = d
                    .lines
                    .iter()
                    .map(|l| {
                        DataTableRow::new(
                            l.id.clone(),
                            vec![
                                l.component_name.clone(),
                                l.amount.clone(),
                                l.discount.clone(),
                            ],
                        )
                    })
                    .collect();
                let pay_rows: Vec<DataTableRow> = d
                    .payments
                    .iter()
                    .map(|p| {
                        DataTableRow::new(
                            p.id.clone(),
                            vec![
                                p.receipt_no.clone(),
                                p.amount.clone(),
                                p.method.clone(),
                                p.status.clone(),
                            ],
                        )
                    })
                    .collect();
                let header = invoice_header_text(inv);
                let invoice_no = inv.invoice_no.clone();
                rsx! {
                    Card {
                        div { class: "erp-detail",
                            h3 { "{invoice_no}" }
                            p { class: "muted", "{header}" }
                            h3 { "Invoice lines" }
                            if line_rows.is_empty() {
                                p { class: "muted", "No lines." }
                            } else {
                                DataTable {
                                    columns: vec![
                                        DataTableColumn::new("c", "Component"),
                                        DataTableColumn::new("a", "Amount"),
                                        DataTableColumn::new("d", "Discount"),
                                    ],
                                    rows: line_rows,
                                    caption: "Invoice lines".to_string(),
                                }
                            }
                            h3 { "Payments" }
                            if pay_rows.is_empty() {
                                p { class: "muted", "No payments yet." }
                            } else {
                                DataTable {
                                    columns: vec![
                                        DataTableColumn::new("r", "Receipt"),
                                        DataTableColumn::new("a", "Amount"),
                                        DataTableColumn::new("m", "Method"),
                                        DataTableColumn::new("s", "Status"),
                                    ],
                                    rows: pay_rows,
                                    caption: "Payments".to_string(),
                                }
                            }
                        }
                    }
                }
            }
        },
        Some(Some(Err(e))) => rsx! { p { class: "error", "Couldn't load invoice: {e}" } },
        _ => rsx! {},
    };

    rsx! {
        section { class: "erp-panel erp-finance",
            h2 { class: "erp-panel-title", "Finance" }
            if let Some(m) = msg() {
                p { class: "error", "{m}" }
            }
            {summary_body}
            h3 { class: "erp-subhead", "Fee structures" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: structure_name(),
                        placeholder: "New structure name".to_string(),
                        on_input: move |v| structure_name.set(v),
                    }
                    Button {
                        label: "Add structure".to_string(),
                        disabled: structure_name().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut structures_handle = structures_handle;
                                let n = structure_name().trim().to_string();
                                spawn(async move {
                                    match create_fee_structure(&cx, &n).await {
                                        Ok(_) => {
                                            structure_name.set(String::new());
                                            structures_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {structures_body}
            h3 { class: "erp-subhead", "Fee components" }
            div { class: "erp-filters",
                label { r#for: "fee-structure", "Structure" }
                select {
                    id: "fee-structure",
                    value: "{selected_structure_value}",
                    onchange: move |evt| selected_structure.set(evt.value()),
                    option { value: "", "Pick a structure…" }
                    for (id, label) in structure_options.iter() {
                        option { key: "{id}", value: "{id}", "{label}" }
                    }
                }
            }
            {components_body}
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: component_name(),
                        placeholder: "Component name (e.g. Tuition)".to_string(),
                        on_input: move |v| component_name.set(v),
                    }
                    Input {
                        value: component_amount(),
                        placeholder: "Amount".to_string(),
                        on_input: move |v| component_amount.set(v),
                    }
                    if component_amount_invalid {
                        p { class: "error", "Amount must be a number." }
                    }
                    Button {
                        label: "Add component".to_string(),
                        disabled: selected_structure().trim().is_empty() || component_name().trim().is_empty() || component_amount().trim().is_empty() || component_amount_invalid,
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut components_handle = components_handle;
                                let mut structures_handle = structures_handle;
                                let sid = selected_structure().trim().to_string();
                                let (n, a) = (component_name().trim().to_string(), component_amount().trim().to_string());
                                if sid.is_empty() || a.parse::<f64>().is_err() {
                                    msg.set(Some("Pick a structure and enter a numeric amount.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    match create_component(&cx, &sid, &n, &a).await {
                                        Ok(_) => {
                                            component_name.set(String::new());
                                            component_amount.set(String::new());
                                            msg.set(None);
                                            components_handle.restart();
                                            structures_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Component create failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            h3 { class: "erp-subhead", "Invoices" }
            div { class: "erp-filters",
                label { r#for: "inv-status", "Status" }
                select {
                    id: "inv-status",
                    value: "{status_filter}",
                    onchange: move |evt| {
                        offset.set(0);
                        status.set(evt.value());
                    },
                    option { value: "", "All" }
                    option { value: "draft", "Draft" }
                    option { value: "issued", "Issued" }
                    option { value: "partial", "Partial" }
                    option { value: "paid", "Paid" }
                    option { value: "overdue", "Overdue" }
                    option { value: "cancelled", "Cancelled" }
                }
                label {
                    input {
                        r#type: "checkbox",
                        checked: overdue_only(),
                        onchange: move |evt| {
                            offset.set(0);
                            overdue_only.set(evt.checked());
                        },
                    }
                    " Overdue only"
                }
            }
            {invoices_body}
            h3 { class: "erp-subhead", "Invoice detail & payments" }
            div { class: "erp-form erp-form--inline",
                Input {
                    value: invoice_id(),
                    placeholder: "Invoice id (UUID)".to_string(),
                    on_input: move |v| invoice_id.set(v),
                }
                Button {
                    label: "Lookup".to_string(),
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Sm,
                    disabled: invoice_id().trim().len() < 8,
                    on_click: move |_| applied_invoice_id.set(invoice_id().trim().to_string()),
                }
                if can_write {
                    Input {
                        value: pay_amount(),
                        placeholder: "Payment amount".to_string(),
                        on_input: move |v| pay_amount.set(v),
                    }
                    Button {
                        label: "Record cash payment".to_string(),
                        disabled: applied_invoice_id().trim().is_empty() || pay_amount().trim().is_empty(),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut invoices_handle = invoices_handle;
                                let mut detail_handle = detail_handle;
                                let mut summary_handle = summary_handle;
                                let (id, amt) = (applied_invoice_id().trim().to_string(), pay_amount().trim().to_string());
                                spawn(async move {
                                    match record_payment(&cx, &id, &amt, "cash").await {
                                        Ok(_) => {
                                            pay_amount.set(String::new());
                                            msg.set(None);
                                            invoices_handle.restart();
                                            // The detail card and the KPI tiles
                                            // both go stale after a payment.
                                            detail_handle.restart();
                                            summary_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Payment failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {detail_body}
            h3 { class: "erp-subhead", "Expenses" }
            if can_write {
                div { class: "erp-form erp-form--inline",
                    Input {
                        value: expense_head(),
                        placeholder: "Head".to_string(),
                        on_input: move |v| expense_head.set(v),
                    }
                    Input {
                        value: expense_amount(),
                        placeholder: "Amount".to_string(),
                        on_input: move |v| expense_amount.set(v),
                    }
                    Input {
                        value: expense_on(),
                        placeholder: "Spent on (YYYY-MM-DD)".to_string(),
                        on_input: move |v| expense_on.set(v),
                    }
                    if !expense_amount().trim().is_empty() && expense_amount().trim().parse::<f64>().is_err() {
                        p { class: "error", "Amount must be a number." }
                    }
                    if !expense_on().trim().is_empty() && !is_valid_ymd(&expense_on()) {
                        p { class: "error", "Spent-on date must be YYYY-MM-DD." }
                    }
                    Button {
                        label: "Add expense".to_string(),
                        disabled: expense_head().trim().is_empty() || expense_amount().trim().is_empty() || expense_on().trim().is_empty() || expense_amount().trim().parse::<f64>().is_err() || !is_valid_ymd(&expense_on()),
                        on_click: {
                            let cx = cx.clone();
                            move |_| {
                                let cx = cx.clone();
                                let mut expenses_handle = expenses_handle;
                                let (h, a, o) = (expense_head().trim().to_string(), expense_amount().trim().to_string(), expense_on().trim().to_string());
                                if a.parse::<f64>().is_err() {
                                    msg.set(Some("Amount must be a number.".to_string()));
                                    return;
                                }
                                if !is_valid_ymd(&o) {
                                    msg.set(Some("Spent-on date must be YYYY-MM-DD.".to_string()));
                                    return;
                                }
                                spawn(async move {
                                    let body = CreateExpenseBody { head: &h, amount: &a, spent_on: &o };
                                    match create_expense(&cx, &body).await {
                                        Ok(_) => {
                                            expense_head.set(String::new());
                                            expense_amount.set(String::new());
                                            expense_on.set(String::new());
                                            expenses_handle.restart();
                                        }
                                        Err(e) => msg.set(Some(format!("Expense failed: {e}"))),
                                    }
                                });
                            }
                        },
                    }
                }
            }
            {expenses_body}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_parses_and_defaults_to_zero() {
        assert_eq!(money_f64("1200.50"), 1200.50);
        assert_eq!(money_f64("  40 "), 40.0);
        assert_eq!(money_f64("garbage"), 0.0);
        assert_eq!(money_f64(""), 0.0);
    }

    #[test]
    fn money_deserializer_accepts_string_and_number() {
        #[derive(serde::Deserialize)]
        struct W {
            #[serde(deserialize_with = "de_money_str", default = "default_money")]
            amount: String,
        }
        let a: W = serde_json::from_str(r#"{"amount":"1200.50"}"#).unwrap();
        assert_eq!(a.amount, "1200.50");
        let b: W = serde_json::from_str(r#"{"amount":1200.5}"#).unwrap();
        assert_eq!(money_f64(&b.amount), 1200.5);
        let c: W = serde_json::from_str(r#"{}"#).unwrap();
        assert_eq!(c.amount, "0");
    }

    #[test]
    fn finance_kpis_render_collected_due_expenses() {
        fn app(s: FinanceSummaryDto) -> Element {
            finance_kpis(&s)
        }
        let s = FinanceSummaryDto {
            collected: "9000".to_string(),
            due: "1500".to_string(),
            overdue: "400".to_string(),
            expenses: "2200".to_string(),
            by_month: vec![],
        };
        let mut vdom = VirtualDom::new_with_props(app, s);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-metric-card"), "got: {html}");
        assert!(html.contains("9000"), "got: {html}");
        assert!(html.contains("400 overdue"), "got: {html}");
    }

    #[test]
    fn monthly_chart_empty_state_and_bars() {
        fn app(rows: Vec<MonthBucketDto>) -> Element {
            finance_monthly_chart(&rows)
        }
        let mut vdom = VirtualDom::new_with_props(app, Vec::<MonthBucketDto>::new());
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("Monthly trends appear"), "got: {html}");

        let rows = vec![MonthBucketDto {
            month: "2026-08".to_string(),
            collected: "5000".to_string(),
            expenses: "1200".to_string(),
        }];
        let mut vdom = VirtualDom::new_with_props(app, rows);
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("ui-chart"), "chart missing: {html}");
    }

    #[test]
    fn invoice_rows_render_balance_and_status() {
        fn app(rows: Vec<DataTableRow>) -> Element {
            rsx! {
                DataTable {
                    columns: vec![DataTableColumn::new("no", "Invoice")],
                    rows,
                    caption: "Invoices".to_string(),
                }
            }
        }
        let items = vec![InvoiceDto {
            id: "i1".to_string(),
            invoice_no: "INV-1".to_string(),
            payable: "1000".to_string(),
            paid: "400".to_string(),
            balance: "600".to_string(),
            status: "partial".to_string(),
            ..Default::default()
        }];
        let mut vdom = VirtualDom::new_with_props(app, invoice_table_rows(&items));
        vdom.rebuild_in_place();
        let html = dioxus_ssr::render(&vdom);
        assert!(html.contains("INV-1"), "got: {html}");
        assert!(html.contains("partial"), "got: {html}");
    }
}
