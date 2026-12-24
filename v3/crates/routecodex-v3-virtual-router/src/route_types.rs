//! Payload-carrying DTOs and pure field projections for `routecodex-v3-virtual-router`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum V3VirtualRouterState {
    #[default]
    Ingress,
    Classified,
    PoolResolved {
        path: V3VirtualRouterPoolPath,
    },
    TargetHit,
}

impl V3VirtualRouterState {
    pub const fn is_ingress(self) -> bool {
        matches!(self, Self::Ingress)
    }

    pub const fn is_classified(self) -> bool {
        matches!(self, Self::Classified)
    }

    pub const fn is_pool_resolved(self) -> bool {
        matches!(self, Self::PoolResolved { .. })
    }

    pub const fn pool_path(self) -> Option<V3VirtualRouterPoolPath> {
        match self {
            Self::PoolResolved { path } => Some(path),
            Self::Ingress | Self::Classified | Self::TargetHit => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3VirtualRouterPoolPath {
    RoutePolicyPool,
    CompactionPool,
    DirectModelPool,
    ClassifiedPool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3ClassifiedTierSpec {
    FirstNonDefault { signal_slot: Option<u8> },
    Default,
}

impl V3ClassifiedTierSpec {
    pub const fn is_default(self) -> bool {
        matches!(self, Self::Default)
    }

    pub const fn non_default_signal_slot(self) -> Option<Option<u8>> {
        match self {
            Self::FirstNonDefault { signal_slot } => Some(signal_slot),
            Self::Default => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum V3VirtualRouterTransitionPlan {
    MarkClassified,
    ResolvePool { path: V3VirtualRouterPoolPath },
    CommitTargetHit,
}

impl V3VirtualRouterTransitionPlan {
    pub const fn into_router_state(self) -> V3VirtualRouterState {
        match self {
            Self::MarkClassified => V3VirtualRouterState::Classified,
            Self::ResolvePool { path } => V3VirtualRouterState::PoolResolved { path },
            Self::CommitTargetHit => V3VirtualRouterState::TargetHit,
        }
    }
}
