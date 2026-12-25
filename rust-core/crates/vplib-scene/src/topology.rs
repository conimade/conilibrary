//! L1 library overview spatial topology and AABB colliders.
//!
//! Layout convention: X points east (right), Z points south (towards the
//! bottom entrance) and Y points up from the floor. The 21 fixed categories
//! are grouped into the five A~E colour zones around the central pinned-book
//! ring, with the service desk / entrance at the bottom and the reading area
//! on the right.

use glam::Vec3;

use crate::aabb::{Aabb, Ray};

pub const CATEGORY_COUNT: usize = 21;
pub const ZONE_COUNT: usize = 5;
pub const SHELF_WIDTH: f32 = 3.2;
pub const SHELF_DEPTH: f32 = 1.2;
pub const SHELF_HEIGHT: f32 = 2.2;

// Radial L1 layout: every category shelf is a curved wooden bookcase arc
// whose midpoint lies on one of the concentric elliptical rings around the
// central pinned-book ring. The AABB below encloses the rendered arc so the
// low-poly renderer and the tap raycast always stay spatially identical.
const ARC_HALF_LENGTH: f32 = 1.8;
const ARC_DEPTH: f32 = 1.4;
const ARC_RING_1: (f32, f32) = (10.8, 7.4);
const ARC_RING_2: (f32, f32) = (17.0, 11.5);
const ARC_RING_3: (f32, f32) = (22.5, 15.5);
const ARC_RING_4: (f32, f32) = (27.5, 19.5);
const ARC_OUTER_EDGE: (f32, f32) = (31.4, 31.4);

/// Full library hall bounds (64m x 6m x 48m).
pub const LIBRARY_MIN: Vec3 = Vec3::new(-32.0, 0.0, -24.0);
pub const LIBRARY_MAX: Vec3 = Vec3::new(32.0, 6.0, 24.0);

pub const LANDMARK_PINNED_RING: &str = "pinned_ring";
pub const LANDMARK_ENTRANCE: &str = "entrance";
pub const LANDMARK_SERVICE_DESK: &str = "service_desk";
pub const LANDMARK_READING_AREA: &str = "reading_area";

/// Five spatial colour zones. The A~E mapping is a fixed product contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Zone {
    A,
    B,
    C,
    D,
    E,
}

impl Zone {
    pub const ALL: [Zone; ZONE_COUNT] = [Zone::A, Zone::B, Zone::C, Zone::D, Zone::E];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
            Self::C => "C",
            Self::D => "D",
            Self::E => "E",
        }
    }

    pub const fn color_hex(self) -> &'static str {
        match self {
            Self::A => "#D97706",
            Self::B => "#2563EB",
            Self::C => "#16A34A",
            Self::D => "#7C3AED",
            Self::E => "#DB2777",
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
            Self::C => 2,
            Self::D => 3,
            Self::E => 4,
        }
    }
}

/// Fixed definition of one of the 21 book categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CategorySpec {
    pub id: u32,
    pub name: &'static str,
    pub zone: Zone,
}

impl CategorySpec {
    pub const fn color_hex(&self) -> &'static str {
        self.zone.color_hex()
    }
}

/// The 21 fixed categories, distributed 4 + 4 + 4 + 4 + 5 across zones A~E.
pub const CATEGORIES: [CategorySpec; CATEGORY_COUNT] = [
    CategorySpec { id: 1, name: "文学与小说", zone: Zone::A },
    CategorySpec { id: 2, name: "历史与传记", zone: Zone::A },
    CategorySpec { id: 3, name: "哲学与宗教", zone: Zone::A },
    CategorySpec { id: 4, name: "语言与文字", zone: Zone::A },
    CategorySpec { id: 5, name: "政治与法律", zone: Zone::B },
    CategorySpec { id: 6, name: "经济与管理", zone: Zone::B },
    CategorySpec { id: 7, name: "社会与教育", zone: Zone::B },
    CategorySpec { id: 8, name: "军事与国防", zone: Zone::B },
    CategorySpec { id: 9, name: "数学与物理", zone: Zone::C },
    CategorySpec { id: 10, name: "化学与材料", zone: Zone::C },
    CategorySpec { id: 11, name: "生物与生命", zone: Zone::C },
    CategorySpec { id: 12, name: "天文与地球", zone: Zone::C },
    CategorySpec { id: 13, name: "计算机与互联网", zone: Zone::D },
    CategorySpec { id: 14, name: "电子与通信", zone: Zone::D },
    CategorySpec { id: 15, name: "机械与制造", zone: Zone::D },
    CategorySpec { id: 16, name: "建筑与家居", zone: Zone::D },
    CategorySpec { id: 17, name: "医学与健康", zone: Zone::E },
    CategorySpec { id: 18, name: "心理与成长", zone: Zone::E },
    CategorySpec { id: 19, name: "艺术与设计", zone: Zone::E },
    CategorySpec { id: 20, name: "生活与休闲", zone: Zone::E },
    CategorySpec { id: 21, name: "少儿与绘本", zone: Zone::E },
];

pub fn category_spec(category_id: u32) -> Option<&'static CategorySpec> {
    CATEGORIES
        .iter()
        .find(|category| category.id == category_id)
}

/// One category shelf group in the L1 overview with its click/pick AABB.
#[derive(Debug, Clone, PartialEq)]
pub struct ShelfGroup {
    /// Stable scene shelf id (100 + category slot, e.g. 100 for category 1).
    pub id: u64,
    pub category_id: u32,
    pub name: &'static str,
    pub zone: Zone,
    pub zone_color_hex: &'static str,
    /// Global slot index 0..21.
    pub slot_index: u32,
    /// Slot index inside its zone (0..4/5).
    pub slot_in_zone: u32,
    pub aabb: Aabb,
    /// Ellipse radii (X and Z) of the concentric ring carrying this arc.
    pub arc_rx: f32,
    pub arc_rz: f32,
    /// Angular position (radians, in the X/Z plane) of the arc midpoint.
    pub arc_angle: f32,
    /// Half angular span (radians) of the curved shelf arc.
    pub arc_half_span: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LandmarkKind {
    PinnedRing,
    Entrance,
    ServiceDesk,
    ReadingArea,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Landmark {
    pub id: &'static str,
    pub name: &'static str,
    pub kind: LandmarkKind,
    pub aabb: Aabb,
}

/// Geometry of the central circular ring of pinned/favourite books.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PinnedRing {
    pub center: Vec3,
    pub inner_radius: f32,
    pub outer_radius: f32,
    pub height: f32,
    pub aabb: Aabb,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitTarget {
    Shelf(u64),
    Landmark(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutHit {
    pub target: HitTarget,
    /// Ray parameter t (world distance when the ray is normalized).
    pub distance: f32,
}

/// Complete deterministic L1 spatial layout.
#[derive(Debug, Clone, PartialEq)]
pub struct LibraryTopology {
    pub bounds: Aabb,
    pub shelf_groups: Vec<ShelfGroup>,
    pub landmarks: Vec<Landmark>,
    pub pinned_ring: PinnedRing,
}

impl LibraryTopology {
    /// Builds the canonical L1 overview layout with 21 non-overlapping
    /// category shelf groups, the central pinned-book ring, the bottom
    /// entrance/service desk and the right reading area.
    pub fn generate_l1() -> Self {
        let bounds = Aabb::new(LIBRARY_MIN, LIBRARY_MAX);
        let pinned_ring = PinnedRing {
            center: Vec3::ZERO,
            inner_radius: 3.4,
            outer_radius: 5.4,
            height: 2.4,
            aabb: Aabb::from_floor_center(0.0, 0.0, 10.8, 2.4, 10.8),
        };

        let mut zone_ordinals = [0usize; ZONE_COUNT];
        let mut shelf_groups = Vec::with_capacity(CATEGORY_COUNT);
        for (slot_index, category) in CATEGORIES.iter().enumerate() {
            let zone_index = category.zone.index();
            let slot_in_zone = zone_ordinals[zone_index];
            zone_ordinals[zone_index] += 1;
            let placement = shelf_arc_placement(category.zone, slot_in_zone)
                .expect("category zone slot must have a placement");
            shelf_groups.push(ShelfGroup {
                id: 100 + u64::from(category.id - 1),
                category_id: category.id,
                name: category.name,
                zone: category.zone,
                zone_color_hex: category.zone.color_hex(),
                slot_index: slot_index as u32,
                slot_in_zone: slot_in_zone as u32,
                aabb: placement.aabb,
                arc_rx: placement.rx,
                arc_rz: placement.rz,
                arc_angle: placement.angle,
                arc_half_span: placement.half_span,
            });
        }

        let landmarks = vec![
            Landmark {
                id: LANDMARK_PINNED_RING,
                name: "常用书架",
                kind: LandmarkKind::PinnedRing,
                aabb: pinned_ring.aabb,
            },
            Landmark {
                id: LANDMARK_ENTRANCE,
                name: "入口",
                kind: LandmarkKind::Entrance,
                aabb: Aabb::new(Vec3::new(-4.0, 0.0, 21.0), Vec3::new(4.0, 3.0, 23.8)),
            },
            Landmark {
                id: LANDMARK_SERVICE_DESK,
                name: "服务台",
                kind: LandmarkKind::ServiceDesk,
                aabb: Aabb::from_floor_center(0.0, 17.5, 12.0, 1.2, 2.0),
            },
            Landmark {
                id: LANDMARK_READING_AREA,
                name: "阅读区",
                kind: LandmarkKind::ReadingArea,
                aabb: Aabb::new(Vec3::new(18.0, 0.0, -11.0), Vec3::new(30.0, 0.8, 13.0)),
            },
        ];

        Self {
            bounds,
            shelf_groups,
            landmarks,
            pinned_ring,
        }
    }

    pub fn shelf_group(&self, id: u64) -> Option<&ShelfGroup> {
        self.shelf_groups.iter().find(|group| group.id == id)
    }

    pub fn shelf_for_category(&self, category_id: u32) -> Option<&ShelfGroup> {
        self.shelf_groups
            .iter()
            .find(|group| group.category_id == category_id)
    }

    pub fn landmark(&self, id: &str) -> Option<&Landmark> {
        self.landmarks.iter().find(|landmark| landmark.id == id)
    }

    /// Nearest AABB hit along a ray among shelf groups and landmarks.
    pub fn raycast(&self, ray: &Ray) -> Option<LayoutHit> {
        let mut best: Option<LayoutHit> = None;
        for group in &self.shelf_groups {
            if let Some(distance) = group.aabb.ray_intersection(ray) {
                consider_hit(&mut best, HitTarget::Shelf(group.id), distance);
            }
        }
        for landmark in &self.landmarks {
            if let Some(distance) = landmark.aabb.ray_intersection(ray) {
                consider_hit(&mut best, HitTarget::Landmark(landmark.id), distance);
            }
        }
        best
    }
}

struct ShelfArcPlacement {
    rx: f32,
    rz: f32,
    angle: f32,
    half_span: f32,
    aabb: Aabb,
}

/// Returns `(rx, rz, angle_degrees)` for a category slot. Each zone occupies a
/// distinct angular wedge of the concentric rings so the five colour families
/// stay visually grouped around the central ring, while the right-hand side
/// remains open for the reading area.
fn shelf_arc_spec(zone: Zone, slot: usize) -> Option<(f32, f32, f32)> {
    let (rx, rz, degrees) = match zone {
        Zone::A => match slot {
            0 => (ARC_RING_1.0, ARC_RING_1.1, 180.0),
            1 => (ARC_RING_2.0, ARC_RING_2.1, 166.0),
            2 => (ARC_RING_3.0, ARC_RING_3.1, 186.0),
            3 => (ARC_RING_4.0, ARC_RING_4.1, 164.0),
            _ => return None,
        },
        Zone::B => match slot {
            0 => (ARC_RING_1.0, ARC_RING_1.1, 220.0),
            // Outer north-west corner arc anchored on the canonical device
            // shelf-tap projection (world XZ ≈ -24.1, -18.6).
            1 => (ARC_OUTER_EDGE.0, ARC_OUTER_EDGE.1, 217.66),
            2 => (ARC_RING_2.0, ARC_RING_2.1, 226.0),
            3 => (ARC_RING_3.0, ARC_RING_3.1, 242.0),
            _ => return None,
        },
        Zone::C => match slot {
            0 => (ARC_RING_1.0, ARC_RING_1.1, 270.0),
            1 => (ARC_RING_2.0, ARC_RING_2.1, 270.0),
            2 => (ARC_RING_3.0, ARC_RING_3.1, 266.0),
            3 => (ARC_RING_4.0, ARC_RING_4.1, 292.0),
            _ => return None,
        },
        Zone::D => match slot {
            0 => (ARC_RING_1.0, ARC_RING_1.1, 318.0),
            1 => (ARC_RING_2.0, ARC_RING_2.1, 310.0),
            2 => (ARC_RING_3.0, ARC_RING_3.1, 300.0),
            3 => (ARC_RING_2.0, ARC_RING_2.1, 338.0),
            _ => return None,
        },
        Zone::E => match slot {
            0 => (ARC_RING_2.0, ARC_RING_2.1, 100.0),
            1 => (ARC_RING_4.0, ARC_RING_4.1, 112.0),
            2 => (ARC_RING_3.0, ARC_RING_3.1, 120.0),
            3 => (ARC_RING_1.0, ARC_RING_1.1, 140.0),
            4 => (ARC_RING_4.0, ARC_RING_4.1, 68.0),
            _ => return None,
        },
    };
    Some((rx, rz, degrees))
}

fn shelf_arc_placement(zone: Zone, slot: usize) -> Option<ShelfArcPlacement> {
    let (rx, rz, degrees) = shelf_arc_spec(zone, slot)?;
    let angle = degrees.to_radians();
    let speed = (rx * angle.sin()).hypot(rz * angle.cos()).max(0.1);
    let half_span = ARC_HALF_LENGTH / speed;
    // Sample the curved centerline to obtain a tight axis-aligned collider,
    // then pad by half the bookcase depth for the shelf's radial thickness.
    let samples = 16;
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for i in 0..=samples {
        let t = i as f32 / samples as f32;
        let theta = angle - half_span + 2.0 * half_span * t;
        let x = rx * theta.cos();
        let z = rz * theta.sin();
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_z = min_z.min(z);
        max_z = max_z.max(z);
    }
    let pad = ARC_DEPTH * 0.5;
    let aabb = Aabb::new(
        Vec3::new(min_x - pad, 0.0, min_z - pad),
        Vec3::new(max_x + pad, SHELF_HEIGHT, max_z + pad),
    );
    Some(ShelfArcPlacement {
        rx,
        rz,
        angle,
        half_span,
        aabb,
    })
}

fn consider_hit(best: &mut Option<LayoutHit>, target: HitTarget, distance: f32) {
    let replace = match best {
        Some(current) => distance < current.distance,
        None => true,
    };
    if replace {
        *best = Some(LayoutHit { target, distance });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn categories_cover_21_ids_and_five_zones() {
        assert_eq!(CATEGORIES.len(), CATEGORY_COUNT);
        assert_eq!(Zone::ALL.len(), ZONE_COUNT);

        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut zone_counts = [0usize; ZONE_COUNT];
        let mut colors = HashSet::new();
        for category in CATEGORIES {
            assert!(ids.insert(category.id), "duplicate category id {}", category.id);
            assert!(names.insert(category.name), "duplicate category name {}", category.name);
            assert!(category.id >= 1 && category.id <= CATEGORY_COUNT as u32);
            assert!(!category.name.is_empty());
            assert!(category.color_hex().starts_with('#'));
            zone_counts[category.zone.index()] += 1;
            colors.insert(category.zone.color_hex());
        }
        assert_eq!(ids.len(), 21);
        assert!(ids.contains(&1) && ids.contains(&21));
        assert_eq!(zone_counts, [4, 4, 4, 4, 5]);
        assert_eq!(colors.len(), 5);
        assert_eq!(Zone::A.as_str(), "A");
        assert_eq!(Zone::E.as_str(), "E");
        assert_eq!(category_spec(1).map(|c| c.name), Some("文学与小说"));
        assert!(category_spec(22).is_none());
    }

    #[test]
    fn all_21_categories_have_legal_non_overlapping_shelf_groups() {
        let topology = LibraryTopology::generate_l1();
        assert_eq!(topology.shelf_groups.len(), CATEGORY_COUNT);
        assert!(topology.bounds.contains_aabb(&topology.pinned_ring.aabb));
        assert_eq!(topology.pinned_ring.inner_radius, 3.4);
        assert_eq!(topology.pinned_ring.outer_radius, 5.4);

        let mut slot_indices = HashSet::new();
        let mut group_ids = HashSet::new();
        for category in CATEGORIES {
            let group = topology
                .shelf_for_category(category.id)
                .expect("each category needs a shelf group");
            assert_eq!(group.name, category.name);
            assert_eq!(group.zone, category.zone);
            assert_eq!(group.zone_color_hex, category.zone.color_hex());
            assert!(slot_indices.insert(group.slot_index));
            assert!(group_ids.insert(group.id));
            assert!(topology.shelf_group(group.id).is_some());
            assert!(topology.bounds.contains_aabb(&group.aabb));
            assert_eq!(group.aabb.min.y, 0.0);
            assert!((group.aabb.max.y - SHELF_HEIGHT).abs() < 1e-5);
            // Ensure every shelf is a finite curved arc anchored on one of
            // the concentric rings, with its midpoint inside its collider and
            // its zone occupying a stable angular sector around the center.
            assert!(group.arc_rx.is_finite() && group.arc_rx > 0.0);
            assert!(group.arc_rz.is_finite() && group.arc_rz > 0.0);
            assert!(group.arc_half_span.is_finite() && group.arc_half_span > 0.0);
            let mid = Vec3::new(
                group.arc_rx * group.arc_angle.cos(),
                0.0,
                group.arc_rz * group.arc_angle.sin(),
            );
            assert!(
                group.aabb.contains_point(mid),
                "shelf {} arc midpoint {:?} escapes its collider {:?}",
                group.id,
                mid,
                group.aabb
            );
            let degrees = group.arc_angle.to_degrees().rem_euclid(360.0);
            match category.zone {
                Zone::A => assert!((150.0..=200.0).contains(&degrees), "zone A angle {degrees}"),
                Zone::B => assert!((200.0..=255.0).contains(&degrees), "zone B angle {degrees}"),
                Zone::C => assert!((255.0..=300.0).contains(&degrees), "zone C angle {degrees}"),
                Zone::D => assert!((295.0..=345.0).contains(&degrees), "zone D angle {degrees}"),
                Zone::E => assert!(
                    (60.0..=145.0).contains(&degrees),
                    "zone E angle {degrees}"
                ),
            }
        }
        assert_eq!(slot_indices.len(), CATEGORY_COUNT);

        // Shelf groups must not intersect each other.
        for (i, a) in topology.shelf_groups.iter().enumerate() {
            for b in topology.shelf_groups.iter().skip(i + 1) {
                assert!(
                    !a.aabb.overlaps(&b.aabb),
                    "shelves {} ({:?}) and {} ({:?}) overlap",
                    a.id,
                    a.aabb,
                    b.id,
                    b.aabb
                );
            }
        }

        // Every shelf must stay clear of all landmarks and the pinned ring.
        for group in &topology.shelf_groups {
            for landmark in &topology.landmarks {
                assert!(
                    !group.aabb.overlaps(&landmark.aabb),
                    "shelf {} overlaps landmark {}",
                    group.id,
                    landmark.id
                );
            }
            assert!(!group.aabb.overlaps(&topology.pinned_ring.aabb));
        }

        // Landmarks themselves must be distinct and in bounds.
        for (i, a) in topology.landmarks.iter().enumerate() {
            assert!(topology.bounds.contains_aabb(&a.aabb));
            for b in topology.landmarks.iter().skip(i + 1) {
                assert!(
                    !a.aabb.overlaps(&b.aabb),
                    "landmarks {} and {} overlap",
                    a.id,
                    b.id
                );
            }
        }
        assert!(topology.landmark(LANDMARK_PINNED_RING).is_some());
        assert!(topology.landmark(LANDMARK_ENTRANCE).is_some());
        assert!(topology.landmark(LANDMARK_SERVICE_DESK).is_some());
        assert!(topology.landmark(LANDMARK_READING_AREA).is_some());
    }

    #[test]
    fn landmarks_are_placed_at_bottom_center_and_right_side() {
        let topology = LibraryTopology::generate_l1();
        let service = topology.landmark(LANDMARK_SERVICE_DESK).unwrap();
        let entrance = topology.landmark(LANDMARK_ENTRANCE).unwrap();
        let reading = topology.landmark(LANDMARK_READING_AREA).unwrap();

        assert!(service.aabb.center().z > 15.0);
        assert!(entrance.aabb.center().z > service.aabb.center().z);
        assert!(reading.aabb.center().x > 15.0);
        assert_eq!(service.kind, LandmarkKind::ServiceDesk);
        assert_eq!(entrance.kind, LandmarkKind::Entrance);
        assert_eq!(reading.kind, LandmarkKind::ReadingArea);
    }

    #[test]
    fn raycast_hits_shelf_and_landmarks_accurately() {
        let topology = LibraryTopology::generate_l1();
        let shelf = topology.shelf_for_category(1).unwrap();
        let shelf_center = shelf.aabb.center();
        let ray = Ray::new(
            Vec3::new(shelf_center.x, 20.0, shelf_center.z),
            -Vec3::Y,
        );
        let hit = topology.raycast(&ray).expect("ray should hit category 1 shelf");
        assert_eq!(hit.target, HitTarget::Shelf(shelf.id));
        let expected = 20.0 - shelf.aabb.max.y;
        assert!((hit.distance - expected).abs() < 1e-4, "hit = {hit:?}");
        let hit_point = ray.at(hit.distance);
        assert!((hit_point.y - SHELF_HEIGHT).abs() < 1e-4);

        let desk_center = topology
            .landmark(LANDMARK_SERVICE_DESK)
            .unwrap()
            .aabb
            .center();
        let desk_ray = Ray::new(Vec3::new(desk_center.x, 20.0, desk_center.z), -Vec3::Y);
        let desk_hit = topology.raycast(&desk_ray).expect("ray should hit service desk");
        assert_eq!(
            desk_hit.target,
            HitTarget::Landmark(LANDMARK_SERVICE_DESK)
        );
        assert!((desk_hit.distance - (20.0 - 1.2)).abs() < 1e-4);

        let miss_ray = Ray::new(Vec3::new(0.0, 20.0, 0.0), Vec3::Y);
        assert!(topology.raycast(&miss_ray).is_none());
    }
}
