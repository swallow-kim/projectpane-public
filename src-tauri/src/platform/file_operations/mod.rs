mod archive;
mod archive_pipe;
mod budget;
mod copy_as;
#[cfg(test)]
mod copy_as_boundary_tests;
#[cfg(test)]
mod copy_as_tests;
mod copy_tree;
mod copy_tree_sink;
mod execute;
mod folder_recycle;
mod guarded_io;
#[cfg(test)]
pub(crate) mod guarded_move;
mod identity;
mod lane;
mod message_pump;
#[cfg(test)]
mod move_results_tests;
mod move_tree;
mod move_tree_sink;
mod new_file;
pub(crate) mod phase_probe;
mod planned;
mod preflight;
mod prepare;
mod progress;
mod recycle;
mod result;
mod sink;
mod sink_checks;
mod sink_state;
mod skip_existing;
mod volume_profile;
mod wsl_move;
mod zip_directory;

pub use folder_recycle::FolderRecycleSnapshot;
pub use identity::{capture_source, is_fixed_local};
pub use lane::NativeFileOperationLane;
pub(crate) use planned::{FolderEntry, NewFile, PlannedPath, remove_if};
pub use preflight::check_plan;
pub use progress::{NativeProgress, NativeProgressSnapshot};

#[cfg(test)]
mod boundary_tests;
#[cfg(test)]
mod directory_copy_tests;
#[cfg(test)]
mod directory_move_tests;
#[cfg(test)]
mod move_tree_tests;
#[cfg(test)]
mod partial_tests;
#[cfg(test)]
mod recycle_batch_tests;
#[cfg(test)]
mod recycle_tests;
#[cfg(test)]
mod skip_existing_boundary_tests;
#[cfg(test)]
mod skip_existing_budget_tests;
#[cfg(test)]
mod skip_existing_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tree_boundary_tests;
#[cfg(test)]
mod volume_profile_tests;
#[cfg(test)]
mod wsl_tests;

mod child_listing;
#[cfg(test)]
mod child_listing_tests;
mod copy_batch;
#[cfg(test)]
mod copy_batch_tests;
mod copy_file2;
#[cfg(test)]
mod copy_file2_tests;
mod copy_scheduler;
#[cfg(test)]
mod copy_scheduler_tests;
mod delete_tree;
#[cfg(test)]
mod delete_tree_tests;
mod recycle_root;
mod size_scan;
mod stream_copy;
#[cfg(test)]
pub(crate) use copy_scheduler::plan_summary;
pub use copy_scheduler::{CopySink, RootNames, copy_roots};
pub use delete_tree::{DeleteMode, HR_CANCELLED, delete_roots};
pub use size_scan::scan_sizes;
pub use stream_copy::copy_root;

#[cfg(test)]
pub(crate) mod bench_fixture;
#[cfg(test)]
mod fast_copy_bench;
