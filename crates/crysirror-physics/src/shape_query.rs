// SPDX-License-Identifier: MPL-2.0
//! Queries on one placed collider without constructing a simulation world.
use crate::{
    Pose, Shape,
    shapes::{build_shape, iso, point, validate_pose, vec3, vector},
};
use anyhow::{Result, ensure};
use glam::Vec3;
use rapier3d::prelude::{Isometry, Ray, SharedShape};

#[derive(Clone)]
pub struct ShapeQuery {
    shape: SharedShape,
    pose: Isometry<f32>,
}

pub struct SurfaceHit {
    pub distance: f32,
    pub normal: Vec3,
    pub point: Vec3,
    /// Original triangle index and barycentric weights, when the ray hit a triangle mesh.
    pub triangle: Option<(u32, [f32; 3])>,
}

impl ShapeQuery {
    pub fn new(shape: &Shape, pose: Pose) -> Result<Self> {
        shape.validate()?;
        validate_pose(pose)?;
        Ok(Self {
            shape: build_shape(shape)?,
            pose: iso(pose),
        })
    }

    /// Place another instance while sharing the immutable shape and its spatial index.
    pub fn at_pose(&self, pose: Pose) -> Result<Self> {
        validate_pose(pose)?;
        Ok(Self {
            shape: self.shape.clone(),
            pose: iso(pose),
        })
    }

    /// Minimum translation of this collider out of an overlapping target.
    pub fn separation(&self, target: &Self) -> Result<Option<(Vec3, f32)>> {
        let contact = rapier3d::parry::query::contact(
            &self.pose,
            self.shape.as_ref(),
            &target.pose,
            target.shape.as_ref(),
            0.0,
        )
        .map_err(|_| anyhow::anyhow!("unsupported physics shape contact"))?;
        Ok(contact
            .filter(|c| c.dist < 0.0)
            .map(|c| (vec3(*c.normal2), -c.dist)))
    }

    /// World-space minimum and maximum.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        let bounds = self.shape.compute_aabb(&self.pose);
        (vec3(bounds.mins.coords), vec3(bounds.maxs.coords))
    }

    /// Points inside the solid project to themselves.
    pub fn closest_point(&self, p: Vec3) -> Vec3 {
        vec3(
            self.shape
                .project_point(&self.pose, &point(p), true)
                .point
                .coords,
        )
    }

    /// First surface reached from outside the solid, in world units.
    pub fn ray_from_outside(
        &self,
        origin: Vec3,
        direction: Vec3,
        max: f32,
        backfaces: bool,
    ) -> Option<SurfaceHit> {
        let direction = direction.try_normalize()?;
        if !origin.is_finite() || max.is_nan() || max < 0.0 {
            return None;
        }
        let ray = Ray::new(point(origin), vector(direction));
        if let Some(mesh) = self.shape.as_trimesh() {
            use rapier3d::parry::query::{
                details::local_ray_intersection_with_triangle, visitors::RayIntersectionsVisitor,
            };
            use rapier3d::prelude::FeatureId;
            let local = ray.inverse_transform_by(&self.pose);
            let mut closest = None;
            let mut limit = max;
            let mut intersect = |&i: &u32| {
                let tri = mesh.triangle(i);
                if let Some((hit, weights)) =
                    local_ray_intersection_with_triangle(&tri.a, &tri.b, &tri.c, &local)
                    && hit.time_of_impact <= limit
                    && (backfaces || hit.feature == FeatureId::Face(0))
                {
                    limit = hit.time_of_impact;
                    closest = Some(SurfaceHit {
                        distance: limit,
                        normal: vec3(self.pose.rotation * hit.normal),
                        point: origin + direction * limit,
                        triangle: Some((i, [weights.x, weights.y, weights.z])),
                    });
                }
                true
            };
            mesh.qbvh()
                .traverse_depth_first(&mut RayIntersectionsVisitor::new(
                    &local,
                    max,
                    &mut intersect,
                ));
            return closest;
        }
        if self.shape.contains_point(&self.pose, &point(origin)) {
            return None;
        }
        let hit = self
            .shape
            .cast_ray_and_get_normal(&self.pose, &ray, max, false)?;
        Some(SurfaceHit {
            distance: hit.time_of_impact,
            triangle: None,
            normal: vec3(hit.normal),
            point: origin + direction * hit.time_of_impact,
        })
    }

    pub fn intersects(&self, other: &Self) -> Result<bool> {
        rapier3d::parry::query::intersection_test(
            &self.pose,
            self.shape.as_ref(),
            &other.pose,
            other.shape.as_ref(),
        )
        .map_err(|_| anyhow::anyhow!("unsupported physics shape intersection"))
    }

    /// First impact of this moving shape with a stationary target. Coordinates
    /// and normal belong to the target surface, in world space.
    pub fn sweep(&self, direction: Vec3, max: f32, target: &Self) -> Result<Option<SurfaceHit>> {
        let Some(unit) = direction.try_normalize() else {
            return Ok(None);
        };
        ensure!(!max.is_nan() && max >= 0.0, "invalid sweep distance");
        if self.intersects(target)? {
            return Ok(None);
        }
        let hit = rapier3d::parry::query::cast_shapes(
            &self.pose,
            &vector(unit),
            self.shape.as_ref(),
            &target.pose,
            &vector(Vec3::ZERO),
            target.shape.as_ref(),
            rapier3d::parry::query::ShapeCastOptions::with_max_time_of_impact(max),
        )
        .map_err(|_| anyhow::anyhow!("unsupported shape sweep"))?;
        Ok(hit.map(|h| SurfaceHit {
            distance: h.time_of_impact,
            triangle: None,
            normal: vec3(target.pose.rotation * *h.normal2),
            point: vec3((target.pose * h.witness2).coords),
        }))
    }
}
