//! Lib unit tests moved up from lower crate groups (workspace split step 2): they run
//! MATLAB code through the engine or use the session/document stores, which src/files,
//! src/export, src/plot and src/matrix must not name.
//! One module per source file; test fn names are unchanged.
mod appearance_tests;
mod axes_colors_tests;
mod bar_replay;
mod baseline_consumer_tests;
mod coordinate_proof_tests;
#[cfg(feature = "plot-export")]
mod eps_tests;
mod fig_axes_color_tests;
mod fig_dark_style_tests;
mod fig_endian_tests;
mod fig_grid_writer_tests;
mod fig_ordered_legend_tests;
mod fig_static_legend_writer_tests;
mod legend_best;
#[cfg(feature = "mat-v73")]
mod mat_v73;
mod matlab_fig;
mod storage_tests;
#[cfg(feature = "plot-export")]
mod svg;
