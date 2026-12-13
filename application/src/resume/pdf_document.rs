use std::collections::{BTreeMap, HashMap};
use std::str::FromStr;

use chrono::NaiveDate;
use domain::models::{DatePrecision, FullResume, PartialDate, Visibility};
use infrastructure::establish_connection;
use shared::resume_document::{
    DocumentEducation, DocumentEducationKeyPoint, DocumentFramework, DocumentLanguage,
    DocumentPortfolioKeyPoint, DocumentPortfolioProject, DocumentPortfolioTechnology,
    DocumentResume, DocumentSkill, DocumentWorkExperience, DocumentWorkExperienceKeyPoint,
    RESUME_DOCUMENT_GENERATOR, RESUME_DOCUMENT_SCHEMA_VERSION, ResumeDocument,
    ResumeDocumentEnvelope,
};
use uuid::Uuid;

use crate::error::ApplicationError;
use crate::resume::common::{app_err_from_diesel_err, find_accessible_resume};
use crate::resume::revision::snapshot::load_full_resume;

/// Loads the complete stored aggregate after applying the same by-id access
/// predicate as markdown export. The returned value is owned and the pooled
/// connection is dropped before the caller enters any render queue.
pub fn load_full_resume_for_pdf(
    resume_id: Uuid,
    user_id: Option<i32>,
) -> Result<FullResume, ApplicationError> {
    find_accessible_resume(resume_id, user_id)?;
    let mut conn = establish_connection();
    load_full_resume(&mut conn, resume_id)
        .map_err(app_err_from_diesel_err)?
        .ok_or_else(|| {
            ApplicationError::NotFound(format!("Resume with id {} not found", resume_id))
        })
}

/// Converts the stored aggregate into the schema-v2 document shape consumed
/// by the css-resume renderer.
pub fn resume_document_from_full_resume(
    full: FullResume,
) -> Result<ResumeDocument, ApplicationError> {
    let FullResume {
        resume,
        education,
        education_key_points,
        skills,
        work_experiences,
        work_experience_key_points,
        portfolio_projects,
        portfolio_key_points,
        portfolio_technologies,
        languages,
        frameworks,
    } = full;

    let education_items = sort_direct(
        education,
        |item| item.display_order,
        |item| item.id,
        |item| item.active,
    );
    let education_parent_ids = minted_parent_ids(&education_items, |item| item.id);
    let education = education_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| DocumentEducation {
            id: index as i32 + 1,
            resume_id: 0,
            education_stage: item.education_stage,
            institution_name: item.institution_name,
            degree: item.degree,
            start_date: partial_date(item.start_date, Some(&item.start_date_precision)),
            end_date: item
                .end_date
                .map(|end| partial_date(end, item.end_date_precision.as_deref())),
            description: item.description,
            display_order: item.display_order,
            active: item.active,
        })
        .collect();

    let education_key_point_items = sort_children(
        education_key_points,
        |item| item.display_order,
        |item| item.id,
    );
    let education_key_points = mint_child_map(
        education_key_point_items,
        &education_parent_ids,
        |item| item.education_id,
        |item| item.active,
        |item, id, parent_id| DocumentEducationKeyPoint {
            id,
            education_id: parent_id,
            key_point: item.key_point,
            display_order: item.display_order,
            active: item.active,
        },
    );

    let skill_items = sort_direct(skills, |item| item.display_order, |item| item.id, |_| true);
    let skills = skill_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| DocumentSkill {
            id: index as i32 + 1,
            resume_id: 0,
            skill_name: item.skill_name,
            confidence_percentage: item.confidence_percentage,
            display_order: item.display_order,
        })
        .collect();

    let work_items = sort_direct(
        work_experiences,
        |item| item.display_order,
        |item| item.id,
        |item| item.active,
    );
    let work_parent_ids = minted_parent_ids(&work_items, |item| item.id);
    let work_experiences = work_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| DocumentWorkExperience {
            id: index as i32 + 1,
            resume_id: 0,
            job_title: item.job_title,
            company_name: item.company_name,
            start_date: partial_date(item.start_date, Some(&item.start_date_precision)),
            end_date: item
                .end_date
                .map(|end| partial_date(end, item.end_date_precision.as_deref())),
            description: item.description,
            display_order: item.display_order,
            active: item.active,
        })
        .collect();

    let work_key_point_items = sort_children(
        work_experience_key_points,
        |item| item.display_order,
        |item| item.id,
    );
    let work_experience_key_points = mint_child_map(
        work_key_point_items,
        &work_parent_ids,
        |item| item.work_experience_id,
        |item| item.active,
        |item, id, parent_id| DocumentWorkExperienceKeyPoint {
            id,
            work_experience_id: parent_id,
            key_point: item.key_point,
            display_order: item.display_order,
            active: item.active,
        },
    );

    let project_items = sort_direct(
        portfolio_projects,
        |item| item.display_order,
        |item| item.id,
        |item| item.active,
    );
    let project_parent_ids = minted_parent_ids(&project_items, |item| item.id);
    let portfolio_projects = project_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| DocumentPortfolioProject {
            id: index as i32 + 1,
            resume_id: 0,
            project_name: item.project_name,
            image_url: item.image_url,
            project_link: item.project_link,
            source_code_link: item.source_code_link,
            description: item.description,
            display_order: item.display_order,
            active: item.active,
            video_url: item.video_url,
        })
        .collect();

    let project_key_point_items = sort_children(
        portfolio_key_points,
        |item| item.display_order,
        |item| item.id,
    );
    let portfolio_key_points = mint_child_map(
        project_key_point_items,
        &project_parent_ids,
        |item| item.portfolio_project_id,
        |item| item.active,
        |item, id, parent_id| DocumentPortfolioKeyPoint {
            id,
            portfolio_project_id: parent_id,
            key_point: item.key_point,
            display_order: item.display_order,
            active: item.active,
        },
    );

    let technology_items = sort_children(
        portfolio_technologies,
        |item| item.display_order,
        |item| item.id,
    );
    let portfolio_technologies = mint_child_map(
        technology_items,
        &project_parent_ids,
        |item| item.portfolio_project_id,
        |item| item.active,
        |item, id, parent_id| DocumentPortfolioTechnology {
            id,
            portfolio_project_id: parent_id,
            technology_name: item.technology_name,
            display_order: item.display_order,
            active: item.active,
        },
    );

    let language_items = sort_direct(
        languages,
        |item| item.display_order,
        |item| item.id,
        |_| true,
    );
    let language_parent_ids = minted_parent_ids(&language_items, |item| item.id);
    let languages = language_items
        .into_iter()
        .enumerate()
        .map(|(index, item)| DocumentLanguage {
            id: index as i32 + 1,
            resume_id: 0,
            language_name: item.language_name,
            display_order: item.display_order,
        })
        .collect();

    let framework_items = sort_children(frameworks, |item| item.display_order, |item| item.id);
    let frameworks = mint_child_map(
        framework_items,
        &language_parent_ids,
        |item| item.language_id,
        |_| true,
        |item, id, parent_id| DocumentFramework {
            id,
            language_id: parent_id,
            framework_name: item.framework_name,
            display_order: item.display_order,
        },
    );

    let visibility = stored_visibility(&resume.visibility)?;
    let document_resume = DocumentResume {
        id: 0,
        name: resume.name,
        profile_image_url: resume.profile_image_url,
        location: resume.location,
        email: resume.email,
        github_url: resume.github_url,
        mobile_number: resume.mobile_number,
        executive_summary: resume.executive_summary,
        visibility,
        video: resume.video,
    };

    Ok(ResumeDocument {
        resume: document_resume,
        education,
        education_key_points,
        skills,
        work_experiences,
        work_experience_key_points,
        portfolio_projects,
        portfolio_key_points,
        portfolio_technologies,
        languages,
        frameworks,
    })
}

/// Wraps the converted document in the schema-v2 envelope at the use-case
/// boundary.
pub fn resume_document_envelope_from_full_resume(
    full: FullResume,
) -> Result<ResumeDocumentEnvelope, ApplicationError> {
    Ok(ResumeDocumentEnvelope {
        schema_version: RESUME_DOCUMENT_SCHEMA_VERSION,
        generator: RESUME_DOCUMENT_GENERATOR.to_string(),
        document: resume_document_from_full_resume(full)?,
    })
}

fn sort_direct<T>(
    mut items: Vec<T>,
    display_order: impl Fn(&T) -> Option<i32>,
    id: impl Fn(&T) -> i32,
    active: impl Fn(&T) -> bool,
) -> Vec<T> {
    items.sort_by_key(|item| (display_order(item).unwrap_or(0), id(item)));
    items.into_iter().filter(|item| active(item)).collect()
}

fn sort_children<T>(
    groups: HashMap<i32, Vec<T>>,
    display_order: impl Fn(&T) -> Option<i32>,
    id: impl Fn(&T) -> i32,
) -> Vec<T> {
    let mut items: Vec<T> = groups.into_values().flatten().collect();
    items.sort_by_key(|item| (display_order(item).unwrap_or(0), id(item)));
    items
}

fn minted_parent_ids<T>(items: &[T], id: impl Fn(&T) -> i32) -> HashMap<i32, i32> {
    items
        .iter()
        .enumerate()
        .map(|(index, item)| (id(item), index as i32 + 1))
        .collect()
}

fn mint_child_map<T, D>(
    items: Vec<T>,
    parent_ids: &HashMap<i32, i32>,
    parent_id: impl Fn(&T) -> i32,
    active: impl Fn(&T) -> bool,
    build: impl Fn(T, i32, i32) -> D,
) -> BTreeMap<i32, Vec<D>> {
    let mut map: BTreeMap<i32, Vec<D>> = BTreeMap::new();
    let mut next_id = 1;
    for item in items {
        if !active(&item) {
            continue;
        }
        let Some(&minted_parent_id) = parent_ids.get(&parent_id(&item)) else {
            continue;
        };
        let id = next_id;
        next_id += 1;
        map.entry(minted_parent_id)
            .or_default()
            .push(build(item, id, minted_parent_id));
    }
    map
}

fn partial_date(canonical: NaiveDate, precision: Option<&str>) -> PartialDate {
    PartialDate {
        canonical,
        precision: precision
            .and_then(|value| DatePrecision::from_str(value).ok())
            .unwrap_or(DatePrecision::Day),
    }
}

fn stored_visibility(value: &str) -> Result<Visibility, ApplicationError> {
    Visibility::from_str(value)
        .map_err(|_| ApplicationError::Internal("Invalid stored resume visibility".to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveDateTime};
    use domain::models::{
        Education, EducationKeyPoint, Framework, Language, PortfolioKeyPoint, PortfolioProject,
        PortfolioTechnology, Resume, Skill, WorkExperience, WorkExperienceKeyPoint,
    };
    use std::collections::HashMap;

    fn date(year: i32, month: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, day).expect("valid date")
    }

    fn timestamp() -> NaiveDateTime {
        date(2024, 1, 1).and_hms_opt(0, 0, 0).expect("valid time")
    }

    fn resume() -> Resume {
        Resume {
            id: Uuid::nil(),
            name: "Stored Resume".to_string(),
            profile_image_url: Some("images/profile.jpg".to_string()),
            location: Some("Manila".to_string()),
            email: "stored@example.com".to_string(),
            github_url: Some("https://github.example/stored".to_string()),
            mobile_number: Some("+100".to_string()),
            created_at: timestamp(),
            updated_at: timestamp(),
            created_by: 7,
            executive_summary: Some("Stored summary".to_string()),
            video: Some("https://video.example/watch".to_string()),
            company_name: Some("Variant company must not render".to_string()),
            role_title: Some("Variant role must not render".to_string()),
            target_date: None,
            target_date_precision: None,
            job_description: Some("Variant job must not render".to_string()),
            variant_label: Some("Variant label must not render".to_string()),
            show_variant_tag: true,
            visibility: "public".to_string(),
            base_resume_id: Some(Uuid::nil()),
        }
    }

    fn education(id: i32, stage: &str, display_order: Option<i32>, active: bool) -> Education {
        Education {
            id,
            education_stage: stage.to_string(),
            institution_name: format!("{} institution", stage),
            degree: Some("BS".to_string()),
            start_date: date(2020, 9, 1),
            end_date: Some(date(2024, 5, 31)),
            description: Some(format!("{} description", stage)),
            display_order,
            created_at: timestamp(),
            active,
            start_date_precision: "month".to_string(),
            end_date_precision: Some("year".to_string()),
            resume_id: Uuid::nil(),
        }
    }

    fn education_key_point(
        id: i32,
        education_id: i32,
        text: &str,
        display_order: Option<i32>,
        active: bool,
    ) -> EducationKeyPoint {
        EducationKeyPoint {
            id,
            education_id,
            key_point: text.to_string(),
            display_order,
            created_at: timestamp(),
            active,
        }
    }

    fn skill(id: i32, name: &str, display_order: Option<i32>) -> Skill {
        Skill {
            id,
            skill_name: name.to_string(),
            confidence_percentage: 80,
            display_order,
            created_at: timestamp(),
            resume_id: Uuid::nil(),
        }
    }

    fn work(id: i32, title: &str, display_order: Option<i32>, active: bool) -> WorkExperience {
        WorkExperience {
            id,
            job_title: title.to_string(),
            company_name: Some(format!("{} company", title)),
            start_date: date(2021, 2, 3),
            end_date: None,
            description: Some(format!("{} description", title)),
            display_order,
            created_at: timestamp(),
            active,
            start_date_precision: "day".to_string(),
            end_date_precision: None,
            resume_id: Uuid::nil(),
        }
    }

    fn work_key_point(
        id: i32,
        work_experience_id: i32,
        text: &str,
        display_order: Option<i32>,
        active: bool,
    ) -> WorkExperienceKeyPoint {
        WorkExperienceKeyPoint {
            id,
            work_experience_id,
            key_point: text.to_string(),
            display_order,
            created_at: timestamp(),
            active,
        }
    }

    fn project(id: i32, name: &str, display_order: Option<i32>, active: bool) -> PortfolioProject {
        PortfolioProject {
            id,
            project_name: name.to_string(),
            image_url: Some(format!("https://img.example/{}", id)),
            project_link: None,
            source_code_link: None,
            description: Some(format!("{} description", name)),
            display_order,
            created_at: timestamp(),
            active,
            video_url: None,
            resume_id: Uuid::nil(),
        }
    }

    fn project_key_point(
        id: i32,
        portfolio_project_id: i32,
        text: &str,
        display_order: Option<i32>,
        active: bool,
    ) -> PortfolioKeyPoint {
        PortfolioKeyPoint {
            id,
            portfolio_project_id,
            key_point: text.to_string(),
            display_order,
            created_at: timestamp(),
            active,
        }
    }

    fn technology(
        id: i32,
        portfolio_project_id: i32,
        name: &str,
        display_order: Option<i32>,
        active: bool,
    ) -> PortfolioTechnology {
        PortfolioTechnology {
            id,
            portfolio_project_id,
            technology_name: name.to_string(),
            display_order,
            created_at: timestamp(),
            active,
        }
    }

    fn language(id: i32, name: &str, display_order: Option<i32>) -> Language {
        Language {
            id,
            language_name: name.to_string(),
            display_order,
            created_at: timestamp(),
            resume_id: Uuid::nil(),
        }
    }

    fn framework(id: i32, language_id: i32, name: &str, display_order: Option<i32>) -> Framework {
        Framework {
            id,
            language_id,
            framework_name: name.to_string(),
            display_order,
            created_at: timestamp(),
        }
    }

    fn grouped<T>(pairs: Vec<(i32, T)>) -> HashMap<i32, Vec<T>> {
        let mut grouped: HashMap<i32, Vec<T>> = HashMap::new();
        for (key, value) in pairs {
            grouped.entry(key).or_default().push(value);
        }
        grouped
    }

    fn empty_full_resume() -> FullResume {
        FullResume {
            resume: resume(),
            education: vec![],
            education_key_points: HashMap::new(),
            skills: vec![],
            work_experiences: vec![],
            work_experience_key_points: HashMap::new(),
            portfolio_projects: vec![],
            portfolio_key_points: HashMap::new(),
            portfolio_technologies: HashMap::new(),
            languages: vec![],
            frameworks: HashMap::new(),
        }
    }

    #[test]
    fn pdf_document_filters_inactive_rows_and_descendants_before_minting() {
        let mut full = empty_full_resume();
        full.education = vec![
            education(10, "inactive education", Some(0), false),
            education(20, "active education", Some(1), true),
        ];
        full.education_key_points = grouped(vec![
            (
                10,
                education_key_point(30, 10, "orphan education point", Some(0), true),
            ),
            (
                20,
                education_key_point(31, 20, "inactive education point", Some(1), false),
            ),
            (
                20,
                education_key_point(32, 20, "active education point", Some(2), true),
            ),
        ]);
        full.work_experiences = vec![
            work(40, "inactive work", Some(0), false),
            work(50, "active work", Some(1), true),
        ];
        full.work_experience_key_points = grouped(vec![
            (
                40,
                work_key_point(60, 40, "orphan work point", Some(0), true),
            ),
            (
                50,
                work_key_point(61, 50, "active work point", Some(1), true),
            ),
        ]);
        full.portfolio_projects = vec![
            project(70, "inactive project", Some(0), false),
            project(80, "active project", Some(1), true),
        ];
        full.portfolio_key_points = grouped(vec![
            (
                80,
                project_key_point(90, 80, "active project point", Some(0), true),
            ),
            (
                70,
                project_key_point(91, 70, "orphan project point", Some(1), true),
            ),
        ]);
        full.portfolio_technologies = grouped(vec![
            (80, technology(92, 80, "inactive tech", Some(0), false)),
            (80, technology(93, 80, "active tech", Some(1), true)),
            (70, technology(94, 70, "orphan tech", Some(2), true)),
        ]);

        let document = resume_document_from_full_resume(full).expect("document");

        assert_eq!(document.education.len(), 1);
        assert_eq!(document.education[0].id, 1);
        assert_eq!(document.education[0].education_stage, "active education");
        let education_points = document
            .education_key_points
            .get(&1)
            .expect("education points");
        assert_eq!(education_points.len(), 1);
        assert_eq!(education_points[0].id, 1);
        assert_eq!(education_points[0].key_point, "active education point");

        assert_eq!(document.work_experiences.len(), 1);
        assert_eq!(document.work_experiences[0].job_title, "active work");
        let work_points = document
            .work_experience_key_points
            .get(&1)
            .expect("work points");
        assert_eq!(work_points.len(), 1);
        assert_eq!(work_points[0].key_point, "active work point");

        assert_eq!(document.portfolio_projects.len(), 1);
        assert_eq!(
            document.portfolio_projects[0].project_name,
            "active project"
        );
        let project_points = document
            .portfolio_key_points
            .get(&1)
            .expect("project points");
        assert_eq!(project_points.len(), 1);
        assert_eq!(project_points[0].key_point, "active project point");
        let technologies = document
            .portfolio_technologies
            .get(&1)
            .expect("technologies");
        assert_eq!(technologies.len(), 1);
        assert_eq!(technologies[0].technology_name, "active tech");

        let serialized = serde_json::to_string(&document).expect("serialize document");
        for forbidden in [
            "inactive education",
            "orphan education point",
            "inactive education point",
            "inactive work",
            "orphan work point",
            "inactive project",
            "orphan project point",
            "inactive tech",
            "orphan tech",
        ] {
            assert!(!serialized.contains(forbidden), "leaked {}", forbidden);
        }
    }

    #[test]
    fn pdf_document_orders_display_order_zero_then_stored_id() {
        let mut full = empty_full_resume();
        full.education = vec![
            education(30, "edu second zero", None, true),
            education(10, "edu ordered", Some(2), true),
            education(20, "edu first zero", None, true),
        ];
        full.skills = vec![
            skill(33, "skill second zero", None),
            skill(11, "skill ordered", Some(2)),
            skill(22, "skill first zero", None),
        ];
        full.languages = vec![
            language(34, "language second zero", None),
            language(12, "language ordered", Some(2)),
            language(23, "language first zero", None),
        ];

        let document = resume_document_from_full_resume(full).expect("document");

        let education_names: Vec<&str> = document
            .education
            .iter()
            .map(|row| row.education_stage.as_str())
            .collect();
        assert_eq!(
            education_names,
            vec!["edu first zero", "edu second zero", "edu ordered"]
        );
        let skill_names: Vec<&str> = document
            .skills
            .iter()
            .map(|row| row.skill_name.as_str())
            .collect();
        assert_eq!(
            skill_names,
            vec!["skill first zero", "skill second zero", "skill ordered"]
        );
        let language_names: Vec<&str> = document
            .languages
            .iter()
            .map(|row| row.language_name.as_str())
            .collect();
        assert_eq!(
            language_names,
            vec![
                "language first zero",
                "language second zero",
                "language ordered"
            ]
        );
    }

    #[test]
    fn pdf_document_mints_contiguous_ids_and_rekeys_child_maps() {
        let mut full = empty_full_resume();
        full.education = vec![
            education(101, "education stored 101", Some(2), true),
            education(102, "education stored 102", Some(1), true),
        ];
        full.education_key_points = grouped(vec![
            (
                101,
                education_key_point(201, 101, "point order zero", None, true),
            ),
            (
                102,
                education_key_point(202, 102, "point order two", Some(2), true),
            ),
            (
                101,
                education_key_point(203, 101, "point order one", Some(1), true),
            ),
        ]);
        full.portfolio_projects = vec![
            project(301, "project stored 301", Some(2), true),
            project(302, "project stored 302", Some(1), true),
        ];
        full.portfolio_technologies = grouped(vec![
            (301, technology(401, 301, "tech order zero", None, true)),
            (302, technology(402, 302, "tech order one", Some(1), true)),
        ]);
        full.languages = vec![
            language(501, "language stored 501", Some(2)),
            language(502, "language stored 502", Some(1)),
        ];
        full.frameworks = grouped(vec![
            (501, framework(601, 501, "framework order zero", None)),
            (502, framework(602, 502, "framework order one", Some(1))),
        ]);

        let document = resume_document_from_full_resume(full).expect("document");

        assert_eq!(document.education[0].id, 1);
        assert_eq!(
            document.education[0].education_stage,
            "education stored 102"
        );
        assert_eq!(document.education[1].id, 2);
        assert_eq!(
            document.education[1].education_stage,
            "education stored 101"
        );
        let first_parent_points = document
            .education_key_points
            .get(&1)
            .expect("parent one points");
        let second_parent_points = document
            .education_key_points
            .get(&2)
            .expect("parent two points");
        assert_eq!(first_parent_points.len(), 1);
        assert_eq!(first_parent_points[0].key_point, "point order two");
        assert_eq!(second_parent_points.len(), 2);
        assert_eq!(second_parent_points[0].key_point, "point order zero");
        assert_eq!(second_parent_points[1].key_point, "point order one");
        let mut all_point_ids: Vec<i32> = document
            .education_key_points
            .values()
            .flatten()
            .map(|row| row.id)
            .collect();
        all_point_ids.sort_unstable();
        assert_eq!(all_point_ids, vec![1, 2, 3]);
        assert!(
            document
                .education_key_points
                .values()
                .flatten()
                .all(|row| row.education_id == 1 || row.education_id == 2)
        );

        assert_eq!(
            document.portfolio_projects[0].project_name,
            "project stored 302"
        );
        assert_eq!(
            document.portfolio_projects[1].project_name,
            "project stored 301"
        );
        assert_eq!(
            document.portfolio_technologies.get(&1).expect("tech one")[0].technology_name,
            "tech order one"
        );
        assert_eq!(
            document.portfolio_technologies.get(&2).expect("tech two")[0].technology_name,
            "tech order zero"
        );
        assert_eq!(document.languages[0].language_name, "language stored 502");
        assert_eq!(document.languages[1].language_name, "language stored 501");
        assert_eq!(
            document.frameworks.get(&1).expect("framework one")[0].framework_name,
            "framework order one"
        );
        assert_eq!(
            document.frameworks.get(&2).expect("framework two")[0].framework_name,
            "framework order zero"
        );
    }

    #[test]
    fn pdf_document_preserves_partial_date_precision_and_resume_fields() {
        let mut full = empty_full_resume();
        full.education = vec![education(1, "dated education", None, true)];
        full.work_experiences = vec![work(2, "dated work", None, true)];

        let document = resume_document_from_full_resume(full).expect("document");

        assert_eq!(document.resume.id, 0);
        assert_eq!(document.resume.name, "Stored Resume");
        assert_eq!(
            document.resume.profile_image_url.as_deref(),
            Some("images/profile.jpg")
        );
        assert_eq!(document.resume.location.as_deref(), Some("Manila"));
        assert_eq!(document.resume.email, "stored@example.com");
        assert_eq!(
            document.resume.github_url.as_deref(),
            Some("https://github.example/stored")
        );
        assert_eq!(document.resume.mobile_number.as_deref(), Some("+100"));
        assert_eq!(
            document.resume.executive_summary.as_deref(),
            Some("Stored summary")
        );
        assert_eq!(document.resume.visibility, Visibility::Public);
        assert_eq!(
            document.resume.video.as_deref(),
            Some("https://video.example/watch")
        );
        assert_eq!(document.education[0].resume_id, 0);
        assert_eq!(
            document.education[0].start_date.precision,
            DatePrecision::Month
        );
        assert_eq!(
            document.education[0].end_date.expect("end date").precision,
            DatePrecision::Year
        );
        assert_eq!(
            document.work_experiences[0].start_date.precision,
            DatePrecision::Day
        );
        assert!(document.work_experiences[0].end_date.is_none());
    }

    #[test]
    fn pdf_document_envelope_reuses_schema_version_and_generator() {
        let envelope =
            resume_document_envelope_from_full_resume(empty_full_resume()).expect("envelope");

        assert_eq!(envelope.schema_version, RESUME_DOCUMENT_SCHEMA_VERSION);
        assert_eq!(envelope.schema_version, 2);
        assert_eq!(envelope.generator, RESUME_DOCUMENT_GENERATOR);
        assert_eq!(envelope.document.resume.id, 0);
    }
}
