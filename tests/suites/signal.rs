// Statistics and signal processing: filters, windows, spectra, FFT and their oracles.
#[path = "../butterworth_band_oracle.rs"]
mod butterworth_band_oracle;
#[path = "../butterworth_bands.rs"]
mod butterworth_bands;
#[path = "../camera_estimate.rs"]
mod camera_estimate;
#[path = "../camera_objects.rs"]
mod camera_objects;
#[path = "../camera_plots.rs"]
mod camera_plots;
#[path = "../camera_undistort.rs"]
mod camera_undistort;
#[path = "../chebyshev1.rs"]
mod chebyshev1;
#[path = "../checkerboard_detect.rs"]
mod checkerboard_detect;
#[path = "../chirp_functions.rs"]
mod chirp_functions;
#[path = "../classifiers.rs"]
mod classifiers;
#[path = "../comm_core.rs"]
mod comm_core;
#[path = "../cosine_windows.rs"]
mod cosine_windows;
#[path = "../designfilt.rs"]
mod designfilt;
#[path = "../dist_fit.rs"]
mod dist_fit;
#[path = "../dist_objects.rs"]
mod dist_objects;
#[path = "../dsp.rs"]
mod dsp;
#[path = "../econ_arima.rs"]
mod econ_arima;
#[path = "../econ_boundary.rs"]
mod econ_boundary;
#[path = "../econ_composite.rs"]
mod econ_composite;
#[path = "../econ_garch.rs"]
mod econ_garch;
#[path = "../econ_small_gaps.rs"]
mod econ_small_gaps;
#[path = "../econ_start.rs"]
mod econ_start;
#[path = "../econ_tests.rs"]
mod econ_tests;
#[path = "../fft.rs"]
mod fft;
#[path = "../filter_analysis.rs"]
mod filter_analysis;
#[path = "../filter_analysis_compat.rs"]
mod filter_analysis_compat;
#[path = "../filter_design_extras.rs"]
mod filter_design_extras;
#[path = "../filter_state.rs"]
mod filter_state;
#[path = "../filtfilt_functions.rs"]
mod filtfilt_functions;
#[path = "../filtic.rs"]
mod filtic;
#[path = "../fir_design_options.rs"]
mod fir_design_options;
#[path = "../fn_stats.rs"]
mod fn_stats;
#[path = "../iir_design.rs"]
mod iir_design;
#[path = "../image_arith.rs"]
mod image_arith;
#[path = "../image_blocks.rs"]
mod image_blocks;
#[path = "../image_brisque.rs"]
mod image_brisque;
#[path = "../image_bwmorph_ops.rs"]
mod image_bwmorph_ops;
#[path = "../image_capacity.rs"]
mod image_capacity;
#[path = "../image_ccitt.rs"]
mod image_ccitt;
#[path = "../image_cform.rs"]
mod image_cform;
#[path = "../image_circles_fmm.rs"]
mod image_circles_fmm;
#[path = "../image_clahe_decorr.rs"]
mod image_clahe_decorr;
#[path = "../image_color.rs"]
mod image_color;
#[path = "../image_color_diff.rs"]
mod image_color_diff;
#[path = "../image_color_lch.rs"]
mod image_color_lch;
#[path = "../image_color_xyz.rs"]
mod image_color_xyz;
#[path = "../image_colorchecker.rs"]
mod image_colorchecker;
#[path = "../image_connectivity.rs"]
mod image_connectivity;
#[path = "../image_conversion_b03.rs"]
mod image_conversion_b03;
#[path = "../image_convert_rest.rs"]
mod image_convert_rest;
#[path = "../image_corner.rs"]
mod image_corner;
#[path = "../image_dct_entropy.rs"]
mod image_dct_entropy;
#[path = "../image_deblur.rs"]
mod image_deblur;
#[path = "../image_dehaze.rs"]
mod image_dehaze;
#[path = "../image_demosaic.rs"]
mod image_demosaic;
#[path = "../image_enhance.rs"]
mod image_enhance;
#[path = "../image_esfr.rs"]
mod image_esfr;
#[path = "../image_esfr_plot.rs"]
mod image_esfr_plot;
#[path = "../image_esfr_sharp.rs"]
mod image_esfr_sharp;
#[path = "../image_exr.rs"]
mod image_exr;
#[path = "../image_fanbeam.rs"]
mod image_fanbeam;
#[path = "../image_fanbeam_inverse.rs"]
mod image_fanbeam_inverse;
#[path = "../image_fiber_gradient.rs"]
mod image_fiber_gradient;
#[path = "../image_fir2d.rs"]
mod image_fir2d;
#[path = "../image_gabor_histmatch.rs"]
mod image_gabor_histmatch;
#[path = "../image_geometry_b08.rs"]
mod image_geometry_b08;
#[path = "../image_grabcut.rs"]
mod image_grabcut;
#[path = "../image_guided_nlm.rs"]
mod image_guided_nlm;
#[path = "../image_hdf4.rs"]
mod image_hdf4;
#[path = "../image_hdr.rs"]
mod image_hdr;
#[path = "../image_hdr_interfile.rs"]
mod image_hdr_interfile;
#[path = "../image_icc.rs"]
mod image_icc;
#[path = "../image_imwrite_formats.rs"]
mod image_imwrite_formats;
#[path = "../image_imwrite_params.rs"]
mod image_imwrite_params;
#[path = "../image_index_rest.rs"]
mod image_index_rest;
#[path = "../image_indexed_cmap.rs"]
mod image_indexed_cmap;
#[path = "../image_integral.rs"]
mod image_integral;
#[path = "../image_ipt_utils.rs"]
mod image_ipt_utils;
#[path = "../image_jp2.rs"]
mod image_jp2;
#[cfg(feature = "plot-export")]
#[path = "../image_jpeg_ext.rs"]
mod image_jpeg_ext;
#[path = "../image_lazysnapping.rs"]
mod image_lazysnapping;
#[path = "../image_local_laplacian.rs"]
mod image_local_laplacian;
#[path = "../image_local_stats.rs"]
mod image_local_stats;
#[path = "../image_lut.rs"]
mod image_lut;
#[path = "../image_metrics.rs"]
mod image_metrics;
#[path = "../image_nifti.rs"]
mod image_nifti;
#[path = "../image_niqe.rs"]
mod image_niqe;
#[path = "../image_nitf.rs"]
mod image_nitf;
#[path = "../image_part1.rs"]
mod image_part1;
#[path = "../image_plots_misc.rs"]
mod image_plots_misc;
#[path = "../image_quadtree.rs"]
mod image_quadtree;
#[path = "../image_radon.rs"]
mod image_radon;
#[path = "../image_raw.rs"]
mod image_raw;
#[path = "../image_reconstruct.rs"]
mod image_reconstruct;
#[path = "../image_regionprops3.rs"]
mod image_regionprops3;
#[path = "../image_regionprops_rest.rs"]
mod image_regionprops_rest;
#[path = "../image_regionprops_table.rs"]
mod image_regionprops_table;
#[path = "../image_regions.rs"]
mod image_regions;
#[path = "../image_roi_math.rs"]
mod image_roi_math;
#[path = "../image_rset.rs"]
mod image_rset;
#[path = "../image_seg_metrics.rs"]
mod image_seg_metrics;
#[path = "../image_segment.rs"]
mod image_segment;
#[path = "../image_skel_geodesic.rs"]
mod image_skel_geodesic;
#[path = "../image_smooth_filters.rs"]
mod image_smooth_filters;
#[path = "../image_strel_nonflat.rs"]
mod image_strel_nonflat;
#[path = "../image_superpixels_geo.rs"]
mod image_superpixels_geo;
#[path = "../image_texture_stats.rs"]
mod image_texture_stats;
#[path = "../image_tiffobj.rs"]
mod image_tiffobj;
#[path = "../image_tonemap.rs"]
mod image_tonemap;
#[path = "../image_volume_filters.rs"]
mod image_volume_filters;
#[path = "../image_volume_geom.rs"]
mod image_volume_geom;
#[path = "../image_volume_gradient.rs"]
mod image_volume_gradient;
#[path = "../image_volume_morph.rs"]
mod image_volume_morph;
#[path = "../imregister.rs"]
mod imregister;
#[path = "../imwarp.rs"]
mod imwarp;
#[path = "../kaiser_functions.rs"]
mod kaiser_functions;
#[path = "../linear_models.rs"]
mod linear_models;
#[path = "../median_functions.rs"]
mod median_functions;
#[path = "../median_oracle.rs"]
mod median_oracle;
#[path = "../ml_classification.rs"]
mod ml_classification;
#[path = "../ml_regression.rs"]
mod ml_regression;
#[path = "../nnet_core.rs"]
mod nnet_core;
#[path = "../nnet_dynamic.rs"]
mod nnet_dynamic;
#[path = "../nnet_train.rs"]
mod nnet_train;
#[path = "../nnet_trainers.rs"]
mod nnet_trainers;
#[path = "../outliers.rs"]
mod outliers;
#[path = "../param_windows.rs"]
mod param_windows;
#[path = "../rate_conversion.rs"]
mod rate_conversion;
#[path = "../rate_conversion_oracle.rs"]
mod rate_conversion_oracle;
#[path = "../registration_3d.rs"]
mod registration_3d;
#[path = "../registration_config.rs"]
mod registration_config;
#[path = "../registration_correlate.rs"]
mod registration_correlate;
#[path = "../registration_demons.rs"]
mod registration_demons;
#[path = "../registration_fit.rs"]
mod registration_fit;
#[path = "../registration_imtransform.rs"]
mod registration_imtransform;
#[path = "../registration_legacy_tforms.rs"]
mod registration_legacy_tforms;
#[path = "../registration_maketform.rs"]
mod registration_maketform;
#[path = "../registration_nonlinear.rs"]
mod registration_nonlinear;
#[path = "../registration_phasecorr.rs"]
mod registration_phasecorr;
#[path = "../registration_tform_utils.rs"]
mod registration_tform_utils;
#[path = "../registration_tforms.rs"]
mod registration_tforms;
#[path = "../registration_tforms3d.rs"]
mod registration_tforms3d;
#[path = "../signal_spectra.rs"]
mod signal_spectra;
#[path = "../signal_timedomain.rs"]
mod signal_timedomain;
#[path = "../small_filter.rs"]
mod small_filter;
#[path = "../sos_filtfilt_functions.rs"]
mod sos_filtfilt_functions;
#[path = "../sound_output.rs"]
mod sound_output;
#[path = "../statistics_functions.rs"]
mod statistics_functions;
#[path = "../stats_distributions.rs"]
mod stats_distributions;
#[path = "../stats_gaps.rs"]
mod stats_gaps;
#[path = "../stats_models.rs"]
mod stats_models;
#[path = "../stats_plots.rs"]
mod stats_plots;
#[path = "../stats_tests.rs"]
mod stats_tests;
#[path = "../volume_seg.rs"]
mod volume_seg;
#[path = "../volume_slice_rgb.rs"]
mod volume_slice_rgb;
#[path = "../volume_viewer3d.rs"]
mod volume_viewer3d;
#[path = "../waveform_functions.rs"]
mod waveform_functions;
#[path = "../wavelet_cwt.rs"]
mod wavelet_cwt;
#[path = "../wavelet_dwt.rs"]
mod wavelet_dwt;
#[path = "../wavelet_mra.rs"]
mod wavelet_mra;
#[path = "../window_functions.rs"]
mod window_functions;
