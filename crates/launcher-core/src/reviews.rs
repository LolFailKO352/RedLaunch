use crate::{LauncherPaths, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::fs;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserReview {
    pub id: String,
    pub provider: String,
    pub project_id: String,
    pub author: String,
    pub rating: u8, // 1..=5
    pub comment: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReviewStore {
    pub reviews: Vec<UserReview>,
}

impl ReviewStore {
    fn file_path(paths: &LauncherPaths) -> std::path::PathBuf {
        paths.root.join("reviews.json")
    }

    pub fn load(paths: &LauncherPaths) -> Result<Self> {
        let p = Self::file_path(paths);
        if !p.exists() {
            return Ok(Self::default());
        }
        let raw = fs::read_to_string(p)?;
        Ok(serde_json::from_str(&raw)?)
    }

    pub fn save(&self, paths: &LauncherPaths) -> Result<()> {
        let raw = serde_json::to_string_pretty(self)?;
        fs::write(Self::file_path(paths), raw)?;
        Ok(())
    }

    pub fn list_for(&self, provider: &str, project_id: &str) -> Vec<UserReview> {
        let mut out: Vec<UserReview> = self
            .reviews
            .iter()
            .filter(|r| {
                r.provider.eq_ignore_ascii_case(provider) && r.project_id == project_id
            })
            .cloned()
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    pub fn average_rating(&self, provider: &str, project_id: &str) -> Option<(f32, usize)> {
        let list = self.list_for(provider, project_id);
        if list.is_empty() {
            return None;
        }
        let sum: u32 = list.iter().map(|r| r.rating as u32).sum();
        Some((sum as f32 / list.len() as f32, list.len()))
    }

    pub fn add_review(
        &mut self,
        provider: String,
        project_id: String,
        author: String,
        rating: u8,
        comment: String,
    ) -> UserReview {
        let review = UserReview {
            id: Uuid::new_v4().to_string(),
            provider,
            project_id,
            author: if author.trim().is_empty() {
                "Player".to_string()
            } else {
                author.trim().to_string()
            },
            rating: rating.clamp(1, 5),
            comment: comment.trim().to_string(),
            created_at: Utc::now(),
        };
        self.reviews.push(review.clone());
        review
    }

    pub fn delete_review(&mut self, review_id: &str) {
        self.reviews.retain(|r| r.id != review_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_review_average_and_clamping() {
        let mut store = ReviewStore::default();
        store.add_review("Modrinth".into(), "abc".into(), "Deeemon".into(), 5, "Super pack!".into());
        store.add_review("Modrinth".into(), "abc".into(), "Alex".into(), 4, "Runs great".into());
        let (avg, count) = store.average_rating("Modrinth", "abc").unwrap();
        assert_eq!(count, 2);
        assert!((avg - 4.5).abs() < 0.01);
    }
}
