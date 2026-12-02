//! The VM size a run gets (VAM image I2, design/vam-image.md 3.2).
//!
//! The deployment's request (today `AgentSpec.resource_requirements`) is raised to the image's
//! floor, rounded up to one of the node's size classes (`VAMD_VM_SIZES`, default
//! `2x512,2x1024,4x2048`) and capped by the operator (`VAMD_VM_MAX`, default `4x2048`). A request
//! above the cap runs at the cap and is recorded as clamped. Classes keep the number of golden
//! snapshots to images times classes.

use crate::golden::{GOLDEN_MEM_MIB, GOLDEN_VCPU};

pub const SIZES_ENV: &str = "VAMD_VM_SIZES";
pub const MAX_ENV: &str = "VAMD_VM_MAX";
const DEFAULT_SIZES: &str = "2x512,2x1024,4x2048";
const DEFAULT_MAX_SIZE: VmSize = VmSize {
    vcpu: 4,
    mem_mib: 2048,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VmSize {
    pub vcpu: u8,
    pub mem_mib: usize,
}

/// The size a run gets and whether the request had to be cut down to the cap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    pub size: VmSize,
    pub clamped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizeClasses {
    /// Sorted by memory, then vCPU; none is above `max`.
    classes: Vec<VmSize>,
}

fn parse_one(token: &str) -> Option<VmSize> {
    let (v, m) = token.trim().split_once(['x', 'X'])?;
    let vcpu: u8 = v.trim().parse().ok().filter(|v| *v > 0)?;
    let mem_mib: usize = m.trim().parse().ok().filter(|m| *m > 0)?;
    Some(VmSize { vcpu, mem_mib })
}

impl SizeClasses {
    /// Reads the two variables; an unreadable value falls back to its default.
    pub fn from_env() -> Self {
        Self::from_values(
            std::env::var(SIZES_ENV).ok().as_deref(),
            std::env::var(MAX_ENV).ok().as_deref(),
        )
    }

    pub fn from_values(sizes: Option<&str>, max: Option<&str>) -> Self {
        let parse_list =
            |raw: &str| -> Vec<VmSize> { raw.split(',').filter_map(parse_one).collect::<Vec<_>>() };
        let mut classes = sizes
            .map(parse_list)
            .filter(|c| !c.is_empty())
            .unwrap_or_else(|| parse_list(DEFAULT_SIZES));
        let max = max.and_then(parse_one).unwrap_or(DEFAULT_MAX_SIZE);
        classes.retain(|c| c.vcpu <= max.vcpu && c.mem_mib <= max.mem_mib);
        if classes.is_empty() {
            classes.push(max);
        }
        classes.sort_by_key(|c| (c.mem_mib, c.vcpu));
        classes.dedup();
        Self { classes }
    }

    /// `request` is `(vcpu, memory MiB)` as authored (zero or negative means none);
    /// `image_floor_mib` is the least memory the image boots with.
    pub fn resolve(&self, request: Option<(i32, i32)>, image_floor_mib: Option<usize>) -> Resolved {
        self.resolve_floor(request, (None, image_floor_mib))
    }

    /// As `resolve`, with the image's `(min vCPU, min memory MiB)`.
    pub fn resolve_floor(
        &self,
        request: Option<(i32, i32)>,
        image_floor: (Option<usize>, Option<usize>),
    ) -> Resolved {
        let (floor_vcpu, image_floor_mib) = image_floor;
        let (mut vcpu, mut mem) = match request {
            Some((v, m)) if v > 0 || m > 0 => (
                if v > 0 {
                    v as usize
                } else {
                    GOLDEN_VCPU as usize
                },
                if m > 0 { m as usize } else { GOLDEN_MEM_MIB },
            ),
            _ => (GOLDEN_VCPU as usize, GOLDEN_MEM_MIB),
        };
        if let Some(floor) = image_floor_mib {
            mem = mem.max(floor);
        }
        if let Some(floor) = floor_vcpu {
            vcpu = vcpu.max(floor);
        }
        vcpu = vcpu.max(1);
        match self
            .classes
            .iter()
            .find(|c| c.vcpu as usize >= vcpu && c.mem_mib >= mem)
        {
            Some(c) => Resolved {
                size: *c,
                clamped: false,
            },
            None => Resolved {
                // The largest class; `classes` is never empty.
                size: self.classes.last().copied().unwrap_or(DEFAULT_MAX_SIZE),
                clamped: true,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(
        classes: &SizeClasses,
        req: Option<(i32, i32)>,
        floor: Option<usize>,
    ) -> (u8, usize, bool) {
        let x = classes.resolve(req, floor);
        (x.size.vcpu, x.size.mem_mib, x.clamped)
    }

    #[test]
    fn no_request_gets_the_node_default() {
        let c = SizeClasses::from_values(None, None);
        assert_eq!(r(&c, None, None), (2, 512, false));
        assert_eq!(r(&c, Some((0, 0)), None), (2, 512, false));
    }

    #[test]
    fn a_request_rounds_up_to_a_class() {
        let c = SizeClasses::from_values(None, None);
        assert_eq!(r(&c, Some((1, 600)), None), (2, 1024, false));
        assert_eq!(r(&c, Some((4, 1500)), None), (4, 2048, false));
        assert_eq!(r(&c, Some((2, 1024)), None), (2, 1024, false));
    }

    #[test]
    fn the_image_floor_raises_vcpus_too() {
        let c = SizeClasses::from_values(None, None);
        let x = c.resolve_floor(Some((1, 512)), (Some(4), Some(1500)));
        assert_eq!((x.size.vcpu, x.size.mem_mib), (4, 2048));
    }

    #[test]
    fn the_image_floor_raises_memory() {
        let c = SizeClasses::from_values(None, None);
        assert_eq!(r(&c, None, Some(900)), (2, 1024, false));
    }

    #[test]
    fn a_request_above_the_cap_runs_at_the_cap_and_is_clamped() {
        let c = SizeClasses::from_values(None, Some("2x1024"));
        assert_eq!(r(&c, Some((4, 2048)), None), (2, 1024, true));
        // Within the cap is not clamped.
        assert_eq!(r(&c, Some((2, 1024)), None), (2, 1024, false));
    }

    #[test]
    fn unreadable_values_fall_back_to_the_defaults() {
        let c = SizeClasses::from_values(Some("lots"), Some("big"));
        assert_eq!(r(&c, Some((4, 2048)), None), (4, 2048, false));
    }

    #[test]
    fn a_cap_below_every_class_is_the_only_class() {
        let c = SizeClasses::from_values(Some("4x4096"), Some("2x1024"));
        assert_eq!(r(&c, None, None), (2, 1024, false));
    }
}
