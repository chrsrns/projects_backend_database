// @generated automatically by Diesel CLI.

diesel::table! {
    api_tokens (id) {
        id -> Uuid,
        #[max_length = 64]
        token_hash -> Varchar,
        user_id -> Int4,
        #[max_length = 255]
        label -> Nullable<Varchar>,
        created_at -> Timestamp,
        expires_at -> Timestamp,
        last_used_at -> Nullable<Timestamp>,
        revoked_at -> Nullable<Timestamp>,
    }
}

diesel::table! {
    education (id) {
        id -> Int4,
        #[max_length = 100]
        education_stage -> Varchar,
        #[max_length = 255]
        institution_name -> Varchar,
        #[max_length = 255]
        degree -> Nullable<Varchar>,
        start_date -> Date,
        end_date -> Nullable<Date>,
        description -> Nullable<Text>,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
        #[max_length = 10]
        start_date_precision -> Varchar,
        #[max_length = 10]
        end_date_precision -> Nullable<Varchar>,
        resume_id -> Uuid,
    }
}

diesel::table! {
    education_key_points (id) {
        id -> Int4,
        education_id -> Int4,
        key_point -> Text,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
    }
}

diesel::table! {
    frameworks (id) {
        id -> Int4,
        language_id -> Int4,
        #[max_length = 255]
        framework_name -> Varchar,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
    }
}

diesel::table! {
    languages (id) {
        id -> Int4,
        #[max_length = 255]
        language_name -> Varchar,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        resume_id -> Uuid,
    }
}

diesel::table! {
    portfolio_key_points (id) {
        id -> Int4,
        portfolio_project_id -> Int4,
        key_point -> Text,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
    }
}

diesel::table! {
    portfolio_projects (id) {
        id -> Int4,
        #[max_length = 255]
        project_name -> Varchar,
        #[max_length = 500]
        image_url -> Nullable<Varchar>,
        #[max_length = 500]
        project_link -> Nullable<Varchar>,
        #[max_length = 500]
        source_code_link -> Nullable<Varchar>,
        description -> Nullable<Text>,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
        #[max_length = 500]
        video_url -> Nullable<Varchar>,
        resume_id -> Uuid,
    }
}

diesel::table! {
    portfolio_technologies (id) {
        id -> Int4,
        portfolio_project_id -> Int4,
        #[max_length = 255]
        technology_name -> Varchar,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
    }
}

diesel::table! {
    resume_revisions (resume_id, revision) {
        resume_id -> Uuid,
        revision -> Int4,
        created_at -> Timestamp,
        created_by -> Int4,
        #[max_length = 32]
        action -> Varchar,
        is_restore -> Bool,
        snapshot -> Jsonb,
    }
}

diesel::table! {
    resumes (id) {
        #[max_length = 255]
        name -> Varchar,
        #[max_length = 500]
        profile_image_url -> Nullable<Varchar>,
        #[max_length = 255]
        location -> Nullable<Varchar>,
        #[max_length = 255]
        email -> Varchar,
        #[max_length = 500]
        github_url -> Nullable<Varchar>,
        #[max_length = 50]
        mobile_number -> Nullable<Varchar>,
        created_at -> Timestamp,
        updated_at -> Timestamp,
        created_by -> Int4,
        executive_summary -> Nullable<Text>,
        #[max_length = 500]
        video -> Nullable<Varchar>,
        #[max_length = 255]
        company_name -> Nullable<Varchar>,
        #[max_length = 255]
        role_title -> Nullable<Varchar>,
        target_date -> Nullable<Date>,
        #[max_length = 10]
        target_date_precision -> Nullable<Varchar>,
        job_description -> Nullable<Text>,
        #[max_length = 255]
        variant_label -> Nullable<Varchar>,
        show_variant_tag -> Bool,
        #[max_length = 10]
        visibility -> Varchar,
        id -> Uuid,
        base_resume_id -> Nullable<Uuid>,
    }
}

diesel::table! {
    sessions (id) {
        id -> Uuid,
        user_id -> Int4,
        expires_at -> Timestamp,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    skills (id) {
        id -> Int4,
        #[max_length = 255]
        skill_name -> Varchar,
        confidence_percentage -> Int4,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        resume_id -> Uuid,
    }
}

diesel::table! {
    users (id) {
        id -> Int4,
        #[max_length = 255]
        email -> Varchar,
        #[max_length = 255]
        password_hash -> Varchar,
        created_at -> Timestamp,
        updated_at -> Timestamp,
    }
}

diesel::table! {
    work_experience_key_points (id) {
        id -> Int4,
        work_experience_id -> Int4,
        key_point -> Text,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
    }
}

diesel::table! {
    work_experiences (id) {
        id -> Int4,
        #[max_length = 255]
        job_title -> Varchar,
        #[max_length = 255]
        company_name -> Nullable<Varchar>,
        start_date -> Date,
        end_date -> Nullable<Date>,
        description -> Nullable<Text>,
        display_order -> Nullable<Int4>,
        created_at -> Timestamp,
        active -> Bool,
        #[max_length = 10]
        start_date_precision -> Varchar,
        #[max_length = 10]
        end_date_precision -> Nullable<Varchar>,
        resume_id -> Uuid,
    }
}

diesel::joinable!(api_tokens -> users (user_id));
diesel::joinable!(education -> resumes (resume_id));
diesel::joinable!(education_key_points -> education (education_id));
diesel::joinable!(frameworks -> languages (language_id));
diesel::joinable!(languages -> resumes (resume_id));
diesel::joinable!(portfolio_key_points -> portfolio_projects (portfolio_project_id));
diesel::joinable!(portfolio_projects -> resumes (resume_id));
diesel::joinable!(portfolio_technologies -> portfolio_projects (portfolio_project_id));
diesel::joinable!(resume_revisions -> resumes (resume_id));
diesel::joinable!(resume_revisions -> users (created_by));
diesel::joinable!(resumes -> users (created_by));
diesel::joinable!(sessions -> users (user_id));
diesel::joinable!(skills -> resumes (resume_id));
diesel::joinable!(work_experience_key_points -> work_experiences (work_experience_id));
diesel::joinable!(work_experiences -> resumes (resume_id));

diesel::allow_tables_to_appear_in_same_query!(
    api_tokens,
    education,
    education_key_points,
    frameworks,
    languages,
    portfolio_key_points,
    portfolio_projects,
    portfolio_technologies,
    resume_revisions,
    resumes,
    sessions,
    skills,
    users,
    work_experience_key_points,
    work_experiences,
);
