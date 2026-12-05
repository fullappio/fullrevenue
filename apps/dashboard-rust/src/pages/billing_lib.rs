//! API shapes for Billing, ported from `apps/dashboard/src/pages/Billing.tsx`.

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct BillingAccount {
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub cancel_at: Option<f64>,
    #[serde(default)]
    pub has_payment_method: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct BillingGate {
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub grace_ends_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Plan {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub includes: Option<Vec<String>>,
    #[serde(default)]
    pub rate: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct UsageProject {
    #[serde(default)]
    pub project_id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub tracked_revenue_usd: f64,
    #[serde(default)]
    pub transactions: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Usage {
    #[serde(default)]
    pub month: String,
    #[serde(default)]
    pub tracked_revenue_usd: f64,
    #[serde(default)]
    pub projects: Vec<UsageProject>,
    #[serde(default)]
    pub bill_usd: f64,
    #[serde(default)]
    pub pro_bill_usd: f64,
    #[serde(default)]
    pub free_up_to_usd: f64,
    #[serde(default)]
    pub cap_usd: f64,
    #[serde(default)]
    pub ceiling_usd: f64,
    #[serde(default)]
    pub period_end: f64,
    #[serde(default)]
    pub computed_at: Option<f64>,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Invoice {
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub amount_due: f64,
    #[serde(default)]
    pub hosted_invoice_url: Option<String>,
    #[serde(default)]
    pub invoice_pdf: Option<String>,
    #[serde(default)]
    pub created_at: f64,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct Billing {
    #[serde(default)]
    pub account: BillingAccount,
    #[serde(default)]
    pub gate: BillingGate,
    #[serde(default)]
    pub plans: Vec<Plan>,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub flags: Vec<String>,
    #[serde(default)]
    pub invoices: Vec<Invoice>,
    #[serde(default)]
    pub stripe_ready: bool,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AccountOwner {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub email: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AccountPlan {
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AccountProject {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub is_owner: bool,
    #[serde(default)]
    pub members: f64,
    #[serde(default)]
    pub owner: Option<AccountOwner>,
    #[serde(default)]
    pub plan: AccountPlan,
}

#[derive(Clone, Debug, Default, serde::Deserialize)]
pub struct AccountProjects {
    #[serde(default)]
    pub items: Vec<AccountProject>,
}

pub const ROLE: [(&str, &str); 3] = [
    ("admin", "Admin"),
    ("developer", "Developer"),
    ("viewer", "Viewer"),
];
