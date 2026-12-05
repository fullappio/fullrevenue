//! Built-in high-converting onboarding templates (Adapty-style).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OnboardingTemplateMeta {
    pub id: &'static str,
    pub name: &'static str,
    pub category: &'static str,
    pub description: &'static str,
    pub screen_count: usize,
}

pub const TEMPLATES: &[OnboardingTemplateMeta] = &[
    OnboardingTemplateMeta {
        id: "fitness_quiz",
        name: "Fitness Personalization Quiz",
        category: "Health & Fitness",
        description: "Goal selection, experience branching, animated plan builder and paywall handoff.",
        screen_count: 5,
    },
    OnboardingTemplateMeta {
        id: "productivity_goals",
        name: "Productivity Focus Flow",
        category: "Productivity",
        description: "Welcome value prop, multi-select focus goals, notification prompt and paywall handoff.",
        screen_count: 4,
    },
    OnboardingTemplateMeta {
        id: "learning_path",
        name: "Language & Learning Path",
        category: "Education",
        description: "Skill level quiz, daily commitment slider, custom plan loader and paywall handoff.",
        screen_count: 4,
    },
    OnboardingTemplateMeta {
        id: "wellness_personalization",
        name: "Wellness & Sleep Check-in",
        category: "Wellness",
        description: "Calm mood check-in, primary focus quiz, social proof testimonial and paywall handoff.",
        screen_count: 4,
    },
    OnboardingTemplateMeta {
        id: "simple_welcome",
        name: "Minimal 2-Step Welcome",
        category: "General",
        description: "Fast value proposition and direct handoff to your native paywall.",
        screen_count: 2,
    },
];

/// Builds a starter onboarding document from one of the built-in template IDs.
pub fn build_template(template_id: &str, paywall_offering_id: Option<&str>) -> Option<Value> {
    let offering = paywall_offering_id
        .map(|id| json!(id))
        .unwrap_or(Value::Null);
    let doc = match template_id {
        "fitness_quiz" => json!({
            "version": 1,
            "default_locale": "en_US",
            "theme": {
                "background": "#0A0A0A",
                "surface": "#161618",
                "primary": "#F7B500",
                "text": "#FFFFFF",
                "muted_text": "#A1A1AA",
                "accent": "#22C55E",
                "corner_radius": 16
            },
            "screens": [
                {
                    "id": "welcome",
                    "kind": "welcome",
                    "title_key": "welcome_title",
                    "subtitle_key": "welcome_sub",
                    "cta_label_key": "cta_start",
                    "skip_allowed": false,
                    "blocks": [
                        { "type": "heading", "text_key": "welcome_title" },
                        { "type": "text", "text_key": "welcome_sub" },
                        { "type": "feature_list", "items": ["feat_1", "feat_2", "feat_3"] }
                    ]
                },
                {
                    "id": "goal",
                    "kind": "quiz",
                    "title_key": "goal_title",
                    "cta_label_key": "cta_continue",
                    "skip_allowed": false,
                    "answer_key": "fitness_goal",
                    "attribute_key": "fitness_goal",
                    "blocks": [
                        {
                            "type": "single_choice",
                            "answer_key": "fitness_goal",
                            "attribute_key": "fitness_goal",
                            "options": [
                                { "id": "lose_weight", "label_key": "opt_lose_weight", "emoji": "🔥" },
                                { "id": "build_muscle", "label_key": "opt_build_muscle", "emoji": "💪" },
                                { "id": "stay_active", "label_key": "opt_stay_active", "emoji": "⚡" }
                            ]
                        }
                    ]
                },
                {
                    "id": "experience",
                    "kind": "quiz",
                    "title_key": "exp_title",
                    "cta_label_key": "cta_continue",
                    "skip_allowed": true,
                    "answer_key": "experience_level",
                    "attribute_key": "experience_level",
                    "blocks": [
                        {
                            "type": "single_choice",
                            "answer_key": "experience_level",
                            "attribute_key": "experience_level",
                            "options": [
                                { "id": "beginner", "label_key": "opt_beginner" },
                                { "id": "intermediate", "label_key": "opt_intermediate" },
                                { "id": "advanced", "label_key": "opt_advanced" }
                            ]
                        }
                    ]
                },
                {
                    "id": "building_plan",
                    "kind": "loader",
                    "title_key": "loader_title",
                    "subtitle_key": "loader_sub",
                    "auto_advance_ms": 2400,
                    "skip_allowed": false,
                    "blocks": [
                        { "type": "progress_loader", "text_key": "loader_title" }
                    ]
                },
                {
                    "id": "paywall_ready",
                    "kind": "paywall_handoff",
                    "title_key": "ready_title",
                    "subtitle_key": "ready_sub",
                    "cta_label_key": "cta_unlock",
                    "skip_allowed": true,
                    "blocks": [
                        { "type": "heading", "text_key": "ready_title" },
                        { "type": "text", "text_key": "ready_sub" }
                    ]
                }
            ],
            "transitions": [
                {
                    "from_screen_id": "goal",
                    "to_screen_id": "building_plan",
                    "priority": 1,
                    "condition": { "op": "eq", "answer_key": "fitness_goal", "value": "stay_active" }
                }
            ],
            "localizations": {
                "en_US": {
                    "welcome_title": "Your personalized training starts here",
                    "welcome_sub": "Answer 2 quick questions to build your custom routine.",
                    "cta_start": "Get Started",
                    "cta_continue": "Continue",
                    "cta_unlock": "See My Plan",
                    "goal_title": "What is your main goal?",
                    "opt_lose_weight": "Burn fat & feel lighter",
                    "opt_build_muscle": "Build lean strength",
                    "opt_stay_active": "Stay consistent daily",
                    "exp_title": "How experienced are you?",
                    "opt_beginner": "Just getting started",
                    "opt_intermediate": "A few times a week",
                    "opt_advanced": "Training hard already",
                    "loader_title": "Building your custom plan…",
                    "loader_sub": "Calibrating weekly workouts and recovery targets",
                    "ready_title": "Your plan is ready",
                    "ready_sub": "Start your free trial and track every session."
                },
                "fr_FR": {
                    "welcome_title": "Votre programme personnalisé commence ici",
                    "welcome_sub": "Répondez à 2 questions rapides pour créer votre routine.",
                    "cta_start": "Commencer",
                    "cta_continue": "Continuer",
                    "cta_unlock": "Voir mon programme",
                    "goal_title": "Quel est votre objectif principal ?",
                    "opt_lose_weight": "Perdre du poids",
                    "opt_build_muscle": "Prendre du muscle",
                    "opt_stay_active": "Rester actif au quotidien",
                    "exp_title": "Quel est votre niveau ?",
                    "opt_beginner": "Débutant",
                    "opt_intermediate": "Intermédiaire",
                    "opt_advanced": "Avancé",
                    "loader_title": "Préparation de votre plan…",
                    "loader_sub": "Ajustement de vos séances hebdomadaires",
                    "ready_title": "Votre plan est prêt",
                    "ready_sub": "Démarrez votre essai gratuit dès maintenant."
                }
            },
            "exit_action": {
                "kind": "open_paywall",
                "offering_id": offering
            }
        }),
        "productivity_goals" => json!({
            "version": 1,
            "default_locale": "en_US",
            "theme": {
                "background": "#FFFFFF",
                "surface": "#F4F4F5",
                "primary": "#18181B",
                "text": "#09090B",
                "muted_text": "#71717A",
                "accent": "#F7B500",
                "corner_radius": 14
            },
            "screens": [
                {
                    "id": "welcome",
                    "kind": "welcome",
                    "title_key": "welcome_title",
                    "subtitle_key": "welcome_sub",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "blocks": [
                        { "type": "heading", "text_key": "welcome_title" },
                        { "type": "text", "text_key": "welcome_sub" }
                    ]
                },
                {
                    "id": "focus_areas",
                    "kind": "quiz",
                    "title_key": "focus_title",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "answer_key": "focus_areas",
                    "attribute_key": "focus_areas",
                    "blocks": [
                        {
                            "type": "multi_choice",
                            "answer_key": "focus_areas",
                            "attribute_key": "focus_areas",
                            "options": [
                                { "id": "deep_work", "label_key": "opt_deep_work" },
                                { "id": "habits", "label_key": "opt_habits" },
                                { "id": "tasks", "label_key": "opt_tasks" }
                            ]
                        }
                    ]
                },
                {
                    "id": "notifications",
                    "kind": "permission",
                    "title_key": "notif_title",
                    "subtitle_key": "notif_sub",
                    "cta_label_key": "cta_allow",
                    "skip_allowed": true,
                    "blocks": [
                        { "type": "permission_prompt", "permission": "notifications", "text_key": "notif_sub" }
                    ]
                },
                {
                    "id": "handoff",
                    "kind": "paywall_handoff",
                    "title_key": "ready_title",
                    "cta_label_key": "cta_unlock",
                    "skip_allowed": true,
                    "blocks": [
                        { "type": "heading", "text_key": "ready_title" }
                    ]
                }
            ],
            "transitions": [],
            "localizations": {
                "en_US": {
                    "welcome_title": "Reclaim 2 hours every day",
                    "welcome_sub": "Let's tailor your focus workspace.",
                    "cta_next": "Continue",
                    "cta_allow": "Enable Reminders",
                    "cta_unlock": "Unlock Pro",
                    "focus_title": "Where do you want to focus first?",
                    "opt_deep_work": "Deep work blocks",
                    "opt_habits": "Daily habits",
                    "opt_tasks": "Task planning",
                    "notif_title": "Stay on track with gentle nudges",
                    "notif_sub": "Users with reminders complete 3x more focus sessions.",
                    "ready_title": "Your focus workspace is ready"
                }
            },
            "exit_action": { "kind": "open_paywall", "offering_id": offering }
        }),
        "learning_path" => json!({
            "version": 1,
            "default_locale": "en_US",
            "theme": {
                "background": "#0F172A",
                "surface": "#1E293B",
                "primary": "#38BDF8",
                "text": "#F8FAFC",
                "muted_text": "#94A3B8",
                "accent": "#F7B500",
                "corner_radius": 16
            },
            "screens": [
                {
                    "id": "level",
                    "kind": "quiz",
                    "title_key": "level_title",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "answer_key": "skill_level",
                    "attribute_key": "skill_level",
                    "blocks": [
                        {
                            "type": "single_choice",
                            "answer_key": "skill_level",
                            "attribute_key": "skill_level",
                            "options": [
                                { "id": "new", "label_key": "opt_new" },
                                { "id": "basics", "label_key": "opt_basics" },
                                { "id": "fluent", "label_key": "opt_fluent" }
                            ]
                        }
                    ]
                },
                {
                    "id": "daily_minutes",
                    "kind": "input",
                    "title_key": "minutes_title",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "answer_key": "daily_minutes",
                    "attribute_key": "daily_minutes",
                    "blocks": [
                        { "type": "slider", "answer_key": "daily_minutes", "min": 5, "max": 60, "step": 5, "default": 15 }
                    ]
                },
                {
                    "id": "loader",
                    "kind": "loader",
                    "title_key": "loader_title",
                    "auto_advance_ms": 2000,
                    "skip_allowed": false,
                    "blocks": [{ "type": "progress_loader", "text_key": "loader_title" }]
                },
                {
                    "id": "ready",
                    "kind": "paywall_handoff",
                    "title_key": "ready_title",
                    "cta_label_key": "cta_start",
                    "skip_allowed": true,
                    "blocks": [{ "type": "heading", "text_key": "ready_title" }]
                }
            ],
            "transitions": [],
            "localizations": {
                "en_US": {
                    "level_title": "What is your current level?",
                    "opt_new": "Complete beginner",
                    "opt_basics": "I know the basics",
                    "opt_fluent": "Looking to master nuance",
                    "minutes_title": "Daily learning goal (minutes)",
                    "loader_title": "Personalizing your lessons…",
                    "ready_title": "Your learning path is ready",
                    "cta_next": "Continue",
                    "cta_start": "Start Free Trial"
                }
            },
            "exit_action": { "kind": "open_paywall", "offering_id": offering }
        }),
        "wellness_personalization" => json!({
            "version": 1,
            "default_locale": "en_US",
            "theme": {
                "background": "#111827",
                "surface": "#1F2937",
                "primary": "#A78BFA",
                "text": "#F9FAFB",
                "muted_text": "#9CA3AF",
                "accent": "#F7B500",
                "corner_radius": 20
            },
            "screens": [
                {
                    "id": "checkin",
                    "kind": "welcome",
                    "title_key": "welcome_title",
                    "subtitle_key": "welcome_sub",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "blocks": [
                        { "type": "heading", "text_key": "welcome_title" },
                        { "type": "text", "text_key": "welcome_sub" }
                    ]
                },
                {
                    "id": "focus",
                    "kind": "quiz",
                    "title_key": "focus_title",
                    "cta_label_key": "cta_next",
                    "skip_allowed": false,
                    "answer_key": "wellness_focus",
                    "attribute_key": "wellness_focus",
                    "blocks": [
                        {
                            "type": "single_choice",
                            "answer_key": "wellness_focus",
                            "attribute_key": "wellness_focus",
                            "options": [
                                { "id": "sleep", "label_key": "opt_sleep" },
                                { "id": "stress", "label_key": "opt_stress" },
                                { "id": "energy", "label_key": "opt_energy" }
                            ]
                        }
                    ]
                },
                {
                    "id": "proof",
                    "kind": "info",
                    "title_key": "proof_title",
                    "cta_label_key": "cta_next",
                    "skip_allowed": true,
                    "blocks": [
                        { "type": "testimonial", "text_key": "proof_quote" }
                    ]
                },
                {
                    "id": "ready",
                    "kind": "paywall_handoff",
                    "title_key": "ready_title",
                    "cta_label_key": "cta_unlock",
                    "skip_allowed": true,
                    "blocks": [{ "type": "heading", "text_key": "ready_title" }]
                }
            ],
            "transitions": [],
            "localizations": {
                "en_US": {
                    "welcome_title": "Breathe easier, sleep deeper",
                    "welcome_sub": "Let's personalize your daily calm routine.",
                    "focus_title": "What brings you here today?",
                    "opt_sleep": "Better sleep",
                    "opt_stress": "Less stress & anxiety",
                    "opt_energy": "Calm daily energy",
                    "proof_title": "Trusted by thousands every night",
                    "proof_quote": "\"I fell asleep in 10 minutes on my very first week.\"",
                    "ready_title": "Your calm plan is ready",
                    "cta_next": "Continue",
                    "cta_unlock": "Try Free"
                }
            },
            "exit_action": { "kind": "open_paywall", "offering_id": offering }
        }),
        "simple_welcome" => json!({
            "version": 1,
            "default_locale": "en_US",
            "theme": {
                "background": "#0A0A0A",
                "surface": "#18181B",
                "primary": "#F7B500",
                "text": "#FFFFFF",
                "muted_text": "#A1A1AA",
                "accent": "#F7B500",
                "corner_radius": 14
            },
            "screens": [
                {
                    "id": "welcome",
                    "kind": "welcome",
                    "title_key": "welcome_title",
                    "subtitle_key": "welcome_sub",
                    "cta_label_key": "cta_continue",
                    "skip_allowed": false,
                    "blocks": [
                        { "type": "heading", "text_key": "welcome_title" },
                        { "type": "text", "text_key": "welcome_sub" }
                    ]
                },
                {
                    "id": "handoff",
                    "kind": "paywall_handoff",
                    "title_key": "ready_title",
                    "cta_label_key": "cta_unlock",
                    "skip_allowed": true,
                    "blocks": [{ "type": "heading", "text_key": "ready_title" }]
                }
            ],
            "transitions": [],
            "localizations": {
                "en_US": {
                    "welcome_title": "Welcome",
                    "welcome_sub": "Everything you need in one place.",
                    "ready_title": "Unlock full access",
                    "cta_continue": "Continue",
                    "cta_unlock": "See Plans"
                }
            },
            "exit_action": { "kind": "open_paywall", "offering_id": offering }
        }),
        _ => return None,
    };
    Some(doc)
}
