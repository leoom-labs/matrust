mod classification_learner_tests {
    use super::*;
    use crate::toolkits::Action;
    use apps::classification_learner::{
        ClassificationLearner, Model, Preset, Spec, Validation, View, script_text,
    };
    use apps::{App, Snapshot};
    use std::collections::BTreeSet;

    fn workspace(setup: &str) -> Snapshot {
        let mut engine = matrust::Engine::default();
        engine.execute(setup).unwrap();
        let mut ws = Snapshot::default();
        ws.sync(&engine.workspace());
        ws
    }
    fn numbers(engine: &matrust::Engine, name: &str) -> Vec<f64> {
        match engine.array(name) {
            Some(matrust::Array::Numeric(m)) => m.data().to_vec(),
            other => panic!("{name}: {other:?}"),
        }
    }
    fn execute(ws: &Snapshot, code: &str) -> matrust::Engine {
        let mut engine = matrust::Engine::default();
        for (n, a) in ws.variables() {
            engine.insert_array(n, a.clone()).unwrap();
        }
        engine
            .execute(code)
            .unwrap_or_else(|e| panic!("{code}\n{e}"));
        engine
    }
    /// The preview's run: the function of the exported script, and what the app
    /// reads from it.
    fn preview(app: &ClassificationLearner, ws: &Snapshot) -> matrust::Engine {
        let (script, preview) = (app.script(ws).unwrap(), app.execution_script(ws).unwrap());
        assert_eq!(
            apps::split_local_functions(&script).1,
            apps::split_local_functions(&preview).1,
            "preview and export run the same function"
        );
        execute(ws, &preview)
    }
    fn train(app: &mut ClassificationLearner, ws: &Snapshot, all: bool) {
        app.train(ws, all);
        let ctx = egui::Context::default();
        let start = std::time::Instant::now();
        while app.running() {
            app.refresh(&ctx);
            assert!(
                start.elapsed().as_secs() < 120,
                "Training timed out: {:?}",
                app.status()
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    fn app(preset: Preset) -> ClassificationLearner {
        let mut app = ClassificationLearner::default();
        app.add(preset);
        app
    }
    const SEPARABLE: &str = "X=[-4 -1;-3 1;-2 -1;-1 1;1 -1;2 1;3 -1;4 1];Y=[1;1;1;1;2;2;2;2];";
    #[test]
    fn classification_learner_smoke_script_and_separable_auc() {
        let ws = workspace(SEPARABLE);
        let mut app = app(Preset::FineKnn);
        app.spec.folds = "2".into();
        train(&mut app, &ws, false);
        assert!(app.models[0].error.is_none(), "{:?}", app.models[0].error);
        let r = app.models[0].result.as_ref().unwrap();
        assert_eq!(r.accuracy, 100.);
        assert_eq!(r.auc, vec![1., 1.]);
        assert_eq!(r.cost, 0.);
        assert_eq!(r.precision, vec![1., 1.]);
        assert_eq!(r.recall, vec![1., 1.]);
        assert_eq!(r.confusion, vec![4., 0., 0., 4.]);
        let script = app.script(&ws).unwrap();
        assert_eq!(
            numbers(&preview(&app, &ws), "clAccuracy"),
            vec![r.accuracy]
        );
        let mut engine = execute(&ws, &script);
        engine.execute("n=trainedModel.NumObservations;").unwrap();
        assert_eq!(numbers(&engine, "n"), vec![8.]);
    }

    /// LCG uniforms and Box-Muller pairs: the Python reference independently
    /// generates precisely these Gaussian data, including the overlapping class.
    fn synthetic(binary: bool) -> Snapshot {
        let mut state = 917u32;
        let mut rows = Vec::new();
        let centers = if binary {
            vec![[-2., -1.], [2., 1.]]
        } else {
            vec![[-2., -0.7], [2., 0.7], [0.2, 0.1]]
        };
        for (k, center) in centers.iter().enumerate() {
            for _ in 0..50 {
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let u = (state as f64 + 0.5) / 4294967296.;
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let v = (state as f64 + 0.5) / 4294967296.;
                let radius = (-2. * u.ln()).sqrt();
                let angle = std::f64::consts::TAU * v;
                let scale = if binary {
                    0.4
                } else if k == 2 {
                    1.2
                } else {
                    0.8
                };
                rows.push([
                    center[0] + scale * radius * angle.cos(),
                    center[1] + scale * radius * angle.sin(),
                ]);
            }
        }
        let n = rows.len();
        let x = (0..2)
            .flat_map(|j| rows.iter().map(move |r| r[j]))
            .collect();
        let y = (0..n).map(|i| (i / 50 + 1) as f64).collect();
        let mut engine = matrust::Engine::default();
        engine
            .insert_array(
                "X",
                matrust::Array::Numeric(matrust::Matrix::from_column_vec(n, 2, x).unwrap()),
            )
            .unwrap();
        engine
            .insert_array(
                "Y",
                matrust::Array::Numeric(matrust::Matrix::from_column_vec(n, 1, y).unwrap()),
            )
            .unwrap();
        let mut ws = Snapshot::default();
        ws.sync(&engine.workspace());
        ws
    }

    #[test]
    fn classification_learner_synthetic_replay_and_sklearn_same_folds() {
        let reference: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/fixtures/classification_learner/reference.json"
        ))
        .unwrap();
        let export = std::env::var_os("MATRUST_CLASSIFICATION_REFERENCE_FOLDS");
        let mut exported = serde_json::Map::new();
        for binary in [false, true] {
            let ws = synthetic(binary);
            let key = if binary { "two" } else { "three" };
            let mut app = ClassificationLearner::default();
            for preset in [
                Preset::MediumTree,
                Preset::LinearDiscriminant,
                Preset::GaussianBayes,
                Preset::LinearSvm,
                Preset::FineKnn,
                Preset::MediumKnn,
            ] {
                app.add(preset);
            }
            train(&mut app, &ws, true);
            let mut fold_ids = Vec::new();
            for i in 0..app.models.len() {
                app.selected = i;
                let row = &app.models[i];
                assert!(
                    row.error.is_none(),
                    "{key} {:?}: {:?}",
                    row.model.preset,
                    row.error
                );
                let r = row.result.as_ref().unwrap();
                let script = app.script(&ws).unwrap();
                assert!(!script.contains("confusionchart") && !script.contains("resubPredict"));
                let engine = preview(&app, &ws);
                assert_eq!(numbers(&engine, "clAccuracy"), vec![r.accuracy]);
                assert_eq!(numbers(&engine, "clConfusion"), r.confusion);
                fold_ids = numbers(&engine, "clFoldId");
                for j in 0..r.classes.len() {
                    assert_eq!(
                        (0..r.classes.len())
                            .map(|k| r.confusion[j + k * r.classes.len()])
                            .sum::<f64>(),
                        50.
                    );
                }
                let reference_key = match row.model.preset {
                    Preset::LinearDiscriminant => Some("lda"),
                    Preset::GaussianBayes => Some("nb"),
                    Preset::FineKnn => Some("knn1"),
                    Preset::MediumKnn => Some("knn10"),
                    _ => None,
                };
                if export.is_none() {
                    assert_eq!(
                        fold_ids,
                        reference[key]["folds"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_f64().unwrap())
                            .collect::<Vec<_>>()
                    );
                    if let Some(model) = reference_key {
                        let expected = reference[key][model].as_f64().unwrap();
                        // GaussianNB's variance convention differs by a small
                        // finite-sample correction; the reference documents 2%.
                        let tolerance = reference["tolerance_percent"][model].as_f64().unwrap();
                        assert!(
                            (r.accuracy - expected).abs() <= tolerance,
                            "{key} {model}: {} versus {expected}",
                            r.accuracy
                        );
                    }
                }
            }
            exported.insert(key.into(), serde_json::json!(fold_ids));
        }
        if let Some(path) = export {
            std::fs::write(path, serde_json::to_string_pretty(&exported).unwrap()).unwrap();
        }
    }

    #[test]
    fn classification_learner_holdout_resubstitution_and_fold_local_preprocessing() {
        let ws = synthetic(false);
        for validation in [
            Validation::Holdout,
            Validation::Resubstitution,
            Validation::KFold,
        ] {
            let mut app = app(Preset::FineKnn);
            app.spec.validation = validation;
            app.spec.standardize = true;
            app.spec.pca = true;
            app.spec.variance = "80".into();
            train(&mut app, &ws, false);
            assert!(app.models[0].error.is_none(), "{:?}", app.models[0].error);
            let script = app.script(&ws).unwrap();
            assert!(
                script.find("for fold").unwrap() < script.find("mu = mean(trainX").unwrap()
            );
            assert!(script.contains("pca(trainX)"));
            assert!(script.contains("pca(finalX)"));
            let shown = preview(&app, &ws);
            assert_eq!(
                numbers(&shown, "clAccuracy"),
                vec![app.models[0].result.as_ref().unwrap().accuracy]
            );
            let mut engine = execute(&ws, &script);
            engine.execute("n=trainedModel.ClassificationModel.NumObservations;yp=trainedModel.predictFcn(X);").unwrap();
            assert_eq!(numbers(&engine, "n"), vec![150.]);
            assert_eq!(numbers(&engine, "yp").len(), 150);
            if validation == Validation::Resubstitution {
                assert_eq!(numbers(&shown, "clAccuracy"), vec![100.]);
            }
            if validation == Validation::Holdout {
                assert!(
                    numbers(&shown, "clPred")
                        .iter()
                        .filter(|v| v.is_finite())
                        .count()
                        < 150
                );
            }
        }
    }

    #[test]
    fn classification_learner_table_labels_and_missing_response() {
        for response in [
            "[1;1;NaN;1;2;2;2;2]",
            "categorical({'a';'a';'';'a';'b';'b';'b';'b'})",
            r#"["a";"a";missing;"a";"b";"b";"b";"b"]"#,
            "{'a';'a';'';'a';'b';'b';'b';'b'}",
            "logical([0;0;0;0;1;1;1;1])",
        ] {
            let setup = format!(
                "{SEPARABLE}Y={response};T=table(X(:,1),X(:,2),Y,'VariableNames',{{'first','second','response'}});"
            );
            let ws = workspace(&setup);
            for table in [false, true] {
                let mut app = app(Preset::FineKnn);
                app.spec.validation = Validation::Resubstitution;
                app.export_predictions = true;
                if table {
                    app.spec.table = true;
                    app.spec.x = "T".into();
                    app.spec.response = "response".into();
                    app.spec.predictors = vec!["first".into(), "second".into()];
                }
                train(&mut app, &ws, false);
                assert!(
                    app.models[0].error.is_none(),
                    "{response} table={table}: {:?}",
                    app.models[0].error
                );
                let r = app.models[0].result.as_ref().unwrap();
                assert_eq!(r.dropped, usize::from(!response.starts_with("logical")));
                assert_eq!(r.accuracy, 100.);
                let mut engine = execute(&ws, &app.script(&ws).unwrap());
                // A logical response has no missing value to ask for.
                let keep = if response.starts_with("logical") {
                    "true(8,1)"
                } else {
                    "~ismissing(Y)"
                };
                engine.execute(&format!("n=trainedModel.NumObservations;keep={keep};yp=predict(trainedModel,X(keep,:));same=isequal(yp,Y(keep));sameValidation=isequal(validationPredictions,Y(keep));")).unwrap();
                assert_eq!(
                    numbers(&engine, "n"),
                    vec![if response.starts_with("logical") {
                        8.
                    } else {
                        7.
                    }]
                );
                assert!(
                    matches!(engine.array("same"),Some(matrust::Array::Logical(v)) if v.data()==[1])
                );
                assert!(
                    matches!(engine.array("sameValidation"),Some(matrust::Array::Logical(v)) if v.data()==[1])
                );
            }
        }
    }

    #[test]
    fn classification_learner_error_rows_continue_stop_and_keep_last_plot() {
        let ws = workspace("X=ones(12,2);Y=[ones(6,1);2*ones(6,1)];");
        let mut app = app(Preset::LinearDiscriminant);
        app.add(Preset::FineKnn);
        app.spec.validation = Validation::Resubstitution;
        train(&mut app, &ws, true);
        assert!(app.models[0].error.is_some());
        assert!(app.models[1].result.is_some());
        assert!(app.models[1].error.is_none());
        let accuracy = app.models[1].result.as_ref().unwrap().accuracy;
        app.models[1].model.parameter = "1000".into();
        train(&mut app, &ws, false);
        assert!(app.models[1].error.is_some());
        assert_eq!(app.models[1].result.as_ref().unwrap().accuracy, accuracy);
        // Wrong options fail a row before starting a worker; next row runs.
        app.add(Preset::GaussianSvm);
        app.models[2].model.scale = "wide".into();
        app.add(Preset::FineKnn);
        train(&mut app, &ws, true);
        assert_eq!(
            app.models[2].error.as_deref(),
            Some("Kernel scale: enter a number, or auto")
        );
        // The limit is said in words, not with the 300 zeros of the smallest number.
        app.models[2].model.scale = "0".into();
        assert_eq!(
            app.models[2].model.fit("X", "Y").unwrap_err(),
            "Kernel scale: enter a number above 0, at most 10000000000, or auto"
        );
        assert!(app.models[3].result.is_some());
        let one = workspace("X=[1;2;3;4];Y=ones(4,1);");
        let mut single = app_for_one_class();
        single.spec.validation = Validation::Resubstitution;
        train(&mut single, &one, true);
        assert!(
            single
                .models
                .iter()
                .all(|r| r.error.as_ref().is_some_and(|s| s.contains("classes")))
        );
        let ctx = egui::Context::default();
        let last = app.models[3].result.as_ref().unwrap().accuracy;
        app.selected = 3;
        app.train(&ws, false);
        app.refresh(&ctx);
        app.stop();
        for _ in 0..5 {
            app.refresh(&ctx);
        }
        assert!(app.stopped);
        assert!(app.models[3].result.is_some());
        // No cancelled result can subsequently replace the last successful plot.
        while app.running() {
            app.refresh(&ctx);
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        assert!(app.stopped);
        assert_eq!(app.models[3].result.as_ref().unwrap().accuracy, last);
        assert_eq!(app.models[3].error.as_deref(), Some("Stopped"));
        assert!(app.script(&ws).is_err());
    }
    fn app_for_one_class() -> ClassificationLearner {
        let mut a = app(Preset::MediumTree);
        a.add(Preset::FineKnn);
        a
    }

    #[test]
    fn classification_learner_export_names_parser_bounds_and_atomic_export() {
        let ws = workspace(SEPARABLE);
        let mut app = app(Preset::FineKnn);
        app.spec.validation = Validation::Resubstitution;
        train(&mut app, &ws, false);
        app.export_predictions = true;
        for name in [
            "mrexp_old",
            "mrexp_had",
            "matrust_export_error",
            "mrexp_complete",
            "X",
            "Y",
            "classificationLearnerRun",
            "bad;name",
            "1bad",
            "for",
            "end",
        ] {
            app.model_name = name.into();
            assert!(app.script(&ws).is_err(), "{name}");
        }
        app.model_name = "validationPredictions".into();
        assert!(app.script(&ws).is_err());
        app.model_name = "trainedModel".into();
        let Action::ExportScript(code) = app.export(&ws).unwrap() else {
            panic!()
        };
        let mut engine = execute(&ws, "trainedModel=123;validationPredictions=456;");
        apps::execute_export(&mut engine, &code).unwrap();
        engine.execute("n=trainedModel.NumObservations;").unwrap();
        assert_eq!(numbers(&engine, "n"), vec![8.]);
        let good = engine.workspace();
        let fail = apps::all_or_nothing(
            "trainedModel=7;error('test failure');",
            &["trainedModel".into()],
        );
        assert!(apps::execute_export(&mut engine, &fail).is_err());
        assert!(
            engine
                .array("trainedModel")
                .unwrap()
                .same_snapshot(&good["trainedModel"])
        );
        let Action::SaveAppScript(kind, saved) = app.generate(&ws, 0).unwrap() else {
            panic!()
        };
        assert_eq!(kind, apps::AppKind::ClassificationLearner);
        assert!(saved.ends_with(&app.script(&ws).unwrap()));
        for malicious in [
            "X);bad=1;clX=(X",
            "X % trailing",
            "X; Y",
            "X)\nerror('injected'); clX=(X",
        ] {
            let spec = Spec {
                x: malicious.into(),
                ..Spec::default()
            };
            assert!(
                script_text(
                    &spec,
                    &Model::new(Preset::FineKnn),
                    &ws,
                    "trainedModel",
                    None
                )
                .is_err()
            );
        }
        for seed in ["42;quit", "1 %comment", "-1", "4294967296"] {
            let spec = Spec {
                seed: seed.into(),
                ..Spec::default()
            };
            assert!(
                script_text(
                    &spec,
                    &Model::new(Preset::FineKnn),
                    &ws,
                    "trainedModel",
                    None
                )
                .is_err()
            );
        }
        app.spec.seed = "43".into();
        assert!(app.script(&ws).is_err());
        let spec = Spec {
            x: "zeros(10001,2)".into(),
            y: "ones(10001,1)".into(),
            ..Spec::default()
        };
        let code = script_text(
            &spec,
            &Model::new(Preset::FineKnn),
            &ws,
            "trainedModel",
            None,
        )
        .unwrap();
        let mut engine = matrust::Engine::default();
        assert!(engine.execute(&code).unwrap_err().contains("limits"));
    }

    #[test]
    fn classification_learner_headless_every_tab_zero_one_twelve_models() {
        let ws = workspace(SEPARABLE);
        let ctx = egui::Context::default();
        for count in [0, 1, 12] {
            let mut app = ClassificationLearner::default();
            for _ in 0..count {
                app.add(Preset::FineKnn);
            }
            if count > 0 {
                app.spec.validation = Validation::Resubstitution;
                train(&mut app, &ws, true);
            }
            for view in View::ALL {
                app.view = view;
                let output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(1440., 900.),
                        )),
                        ..Default::default()
                    },
                    |ui| app.show(ui, &ws, false, &mut None),
                );
                assert!(!output.shapes.is_empty());
                for label in [
                    "INPUTS",
                    "VALIDATION",
                    "OUTPUT",
                    "Train selected",
                    "Train all",
                    "Generate script",
                ] {
                    assert!(painted(&output, label), "{count} {view:?}: {label}");
                }
            }
        }
        assert_eq!(
            apps::AppKind::from_tab(matrust::session::ToolTab::ClassificationLearner),
            Some(apps::AppKind::ClassificationLearner)
        );
    }
    #[test]
    fn classification_learner_other_presets_and_edited_options() {
        let ws = synthetic(true);
        let mut app = ClassificationLearner::default();
        for preset in [
            Preset::FineTree,
            Preset::CoarseTree,
            Preset::QuadraticDiscriminant,
            Preset::GaussianSvm,
            Preset::Logistic,
            Preset::Linear,
            Preset::BaggedTrees,
            Preset::BoostedTrees,
        ] {
            app.add(preset);
            let model = &mut app.models.last_mut().unwrap().model;
            if preset == Preset::GaussianSvm {
                model.scale = "1.5".into();
                model.parameter = "2".into();
            }
            if matches!(preset, Preset::BaggedTrees | Preset::BoostedTrees) {
                model.parameter = "3".into();
                model.rate = "0.2".into();
            }
        }
        app.spec.validation = Validation::Resubstitution;
        train(&mut app, &ws, true);
        for row in &app.models {
            assert!(
                row.error.is_none(),
                "{:?}: {:?}",
                row.model.preset,
                row.error
            );
            assert!(row.result.is_some());
        }
        let mut model = Model::new(Preset::FineTree);
        model.leaf = "1);error('bad');x=(1".into();
        assert!(model.fit("X", "Y").is_err());
        model = Model::new(Preset::LinearDiscriminant);
        model.parameter = "0.2".into();
        assert!(model.fit("X", "Y").unwrap().contains("'Gamma', 0.2"));
    }

    #[test]
    fn classification_learner_every_offered_preset_trains_with_two_and_three_classes() {
        for binary in [true, false] {
            let ws = synthetic(binary);
            let mut app = ClassificationLearner::default();
            for preset in Preset::ALL {
                app.add(preset);
                let model = &mut app.models.last_mut().unwrap().model;
                if matches!(preset, Preset::BaggedTrees | Preset::BoostedTrees) {
                    model.parameter = "3".into();
                }
            }
            app.spec.folds = "2".into();
            train(&mut app, &ws, true);
            for row in &app.models {
                assert!(
                    row.error.is_none(),
                    "{:?}: {:?}",
                    row.model.preset,
                    row.error
                );
                // The classes are 4 to 5 standard deviations apart, the third
                // one lies between them: far better than a guess.
                let accuracy = row.result.as_ref().unwrap().accuracy;
                let least = if binary { 95. } else { 60. };
                assert!(accuracy > least, "{:?}: {accuracy}", row.model.preset);
            }
        }
    }

    /// The three kinds of ground as in a table: names, and values of very
    /// different size.
    const GROUND: &str = "T=table([1;2;3;4;5;6;7;8;9],[100;200;150;900;800;850;500;550;400],\
        {'concrete';'concrete';'concrete';'grass';'grass';'grass';'gravel';'gravel';'gravel'},\
        'VariableNames',{'shaking','peak','ground'});";
    fn ground_app(preset: Preset) -> ClassificationLearner {
        let mut app = app(preset);
        app.spec.table = true;
        app.spec.x = "T".into();
        app.spec.response = "ground".into();
        app.spec.predictors = vec!["shaking".into(), "peak".into()];
        app.spec.validation = Validation::Resubstitution;
        app
    }

    #[test]
    fn classification_learner_export_leaves_only_the_chosen_names() {
        let ws = workspace(GROUND);
        for (standardize, predictions) in [(false, false), (true, true)] {
            let mut app = ground_app(Preset::MediumTree);
            app.spec.standardize = standardize;
            app.export_predictions = predictions;
            train(&mut app, &ws, false);
            let Some(Action::ExportScript(export)) = app.export(&ws) else {
                panic!("{:?}", app.script(&ws))
            };
            let Some(Action::SaveAppScript(_, saved)) = app.generate(&ws, 0) else {
                panic!()
            };
            let mut names = BTreeSet::from(["T", "trainedModel"]);
            if predictions {
                names.insert("validationPredictions");
            }
            for code in [export, saved] {
                let engine = execute(&ws, &code);
                let workspace = engine.workspace();
                let left: BTreeSet<_> = workspace.keys().map(String::as_str).collect();
                assert_eq!(left, names);
            }
        }
    }

    /// Mean and standard deviation by hand: of 1..9 they are 5 and
    /// sqrt(60/8), of 100..900 the sum 4450 / 9 and the root of
    /// (2 957 500 - 4450^2 / 9) / 8.
    #[test]
    fn classification_learner_exported_struct_carries_mean_and_scale() {
        let ws = workspace(GROUND);
        let mut app = ground_app(Preset::FineKnn);
        app.spec.standardize = true;
        train(&mut app, &ws, false);
        let mut engine = execute(&ws, &app.script(&ws).unwrap());
        engine
            .execute(
                "mu=trainedModel.PredictorMean;sigma=trainedModel.PredictorScale;\
                 center=trainedModel.PCACenter;axes_=trainedModel.PCACoefficients;\
                 same=double(isequal(trainedModel.predictFcn([T.shaking T.peak]),T.ground));",
            )
            .unwrap();
        let close = |name: &str, expected: [f64; 2]| {
            for (a, b) in numbers(&engine, name).iter().zip(expected) {
                assert!((a - b).abs() < 1e-12 * b.abs().max(1.), "{name}: {a} {b}");
            }
        };
        close("mu", [5., 4450. / 9.]);
        close(
            "sigma",
            [
                (60_f64 / 8.).sqrt(),
                ((2_957_500. - 4450_f64.powi(2) / 9.) / 8.).sqrt(),
            ],
        );
        assert_eq!(numbers(&engine, "center"), [0., 0.]);
        assert_eq!(numbers(&engine, "axes_"), [1., 0., 0., 1.]);
        assert_eq!(numbers(&engine, "same"), [1.]);
    }

    fn frame(app: &mut ClassificationLearner, ws: &Snapshot) -> egui::FullOutput {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let input = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1440., 1200.),
            )),
            ..Default::default()
        };
        // The second frame has the sizes that the first one measured.
        crate::headless::run(&ctx, input(), |ui| app.show(ui, ws, false, &mut None));
        crate::headless::run(&ctx, input(), |ui| app.show(ui, ws, false, &mut None))
    }
    /// A painted text: its colour and its lines.
    fn text(output: &egui::FullOutput, start: &str) -> (egui::Color32, Vec<String>) {
        output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text().starts_with(start) => Some((
                    t.galley.job.sections[0].format.color,
                    t.galley.rows.iter().map(|r| r.text()).collect(),
                )),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{start} is not painted"))
    }
    fn palette() -> &'static crate::tokens::Palette {
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        crate::tokens::palette(&ctx)
    }

    #[test]
    fn classification_learner_requests_are_grey_and_failures_red() {
        let ws = workspace(GROUND);
        let p = palette();
        let mut app = ground_app(Preset::MediumTree);
        let output = frame(&mut app, &ws);
        assert_eq!(text(&output, "Train the selected model").0, p.text_muted);
        train(&mut app, &ws, false);
        assert!(painted(&frame(&mut app, &ws), "Trained"));
        app.spec.standardize = true;
        let output = frame(&mut app, &ws);
        assert_eq!(text(&output, "Inputs changed.").0, p.text_muted);
        assert!(painted(&output, "Out of date"));
        app.spec.standardize = false;
        assert!(!painted(&frame(&mut app, &ws), "Out of date"));
        // The data changed.
        let mut later = Snapshot::default();
        let mut engine = matrust::Engine::default();
        engine.execute(GROUND).unwrap();
        later.sync(&engine.workspace());
        engine.execute("T.peak(1)=101;").unwrap();
        later.sync(&engine.workspace());
        assert!(painted(&frame(&mut app, &later), "Out of date"));
        // A name that cannot be used is an error.
        app.model_name = "T".into();
        let output = frame(&mut app, &ws);
        assert_eq!(text(&output, "Output names must differ").0, p.error);
    }

    #[test]
    fn classification_learner_table_list_says_what_to_choose() {
        let one = workspace(GROUND);
        let two = workspace(&format!("{GROUND}U=T;"));
        let mut app = app(Preset::MediumTree);
        app.spec.table = true;
        app.spec.x.clear();
        let output = frame(&mut app, &workspace("X=1;"));
        assert!(painted(&output, "No table in the workspace"));
        assert!(painted(&frame(&mut app, &two), "Choose a table"));
        assert!(app.spec.x.is_empty());
        let output = frame(&mut app, &one);
        assert_eq!(app.spec.x, "T");
        assert!(painted(&output, "Choose a variable"));
    }

    #[test]
    fn classification_learner_scatter_names_axes_and_tells_classes_apart() {
        let ws = workspace(GROUND);
        // One leaf for everything: six of nine points are misclassified.
        let mut app = ground_app(Preset::MediumTree);
        app.models[0].model.leaf = "9".into();
        train(&mut app, &ws, false);
        app.view = View::Scatter;
        let output = frame(&mut app, &ws);
        for label in [
            "Horizontal: shaking",
            "Vertical: peak",
            "shaking",
            "peak",
            "concrete",
            "grass",
            "gravel",
            "Misclassified",
        ] {
            assert!(painted(&output, label), "{label}");
        }
        // Three points per class and one picture in the legend.
        let color = crate::response_plot::series_color;
        let count = |k: usize| {
            output
                .shapes
                .iter()
                .filter(|s| match &s.shape {
                    egui::Shape::Circle(c) => c.fill == color(k),
                    egui::Shape::Path(path) => path.fill == color(k),
                    _ => false,
                })
                .count()
        };
        assert_eq!([count(0), count(1), count(2)], [4, 4, 4]);
        // The legend stands above the plot, not in it. A text of the plot itself
        // would be clipped to the frame of the points.
        let points = output.shapes.iter().rev().find_map(|s| match &s.shape {
            egui::Shape::Path(path) if path.fill == color(1) => Some(s.clip_rect),
            _ => None,
        });
        let legend = output.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == "Misclassified" => {
                Some(t.visual_bounding_rect())
            }
            _ => None,
        });
        assert!(legend.unwrap().bottom() <= points.unwrap().top());
        // Without a table the predictors have numbers.
        let ws = workspace(SEPARABLE);
        let mut app = self::app(Preset::FineKnn);
        app.spec.validation = Validation::Resubstitution;
        train(&mut app, &ws, false);
        app.view = View::Scatter;
        let output = frame(&mut app, &ws);
        assert!(painted(&output, "Predictor 1") && painted(&output, "Predictor 2"));
    }

    #[test]
    fn classification_learner_roc_has_one_colour_per_class_and_the_diagonal() {
        let ws = synthetic(false);
        let mut app = app(Preset::MediumKnn);
        train(&mut app, &ws, false);
        app.view = View::Roc;
        let output = frame(&mut app, &ws);
        let color = crate::response_plot::series_color;
        for k in 0..3 {
            let drawn = output.shapes.iter().any(|s| {
                matches!(&s.shape, egui::Shape::Path(path)
                    if path.points.len() > 2
                        && path.stroke.color == egui::epaint::ColorMode::Solid(color(k)))
            });
            assert!(drawn, "class {k}");
        }
        assert!(painted(&output, "Chance"));
    }

    #[test]
    fn classification_learner_call_breaks_between_words_and_the_message_stands_once() {
        let ws = workspace(GROUND);
        for (preset, call) in [
            (Preset::MediumTree, "fitctree("),
            (Preset::LinearSvm, "fitcecoc("),
            (Preset::BoostedTrees, "fitcensemble("),
        ] {
            let mut app = ground_app(preset);
            app.models[0].model.leaf = "3".into();
            train(&mut app, &ws, false);
            let output = frame(&mut app, &ws);
            let lines = text(&output, call).1;
            assert!(lines.len() > 1, "{lines:?}");
            for line in &lines[..lines.len() - 1] {
                assert!(line.trim_end().ends_with(','), "{lines:?}");
                assert_eq!(line.matches('\'').count() % 2, 0, "{lines:?}");
            }
            assert!(!lines.concat().contains("boostMethod"));
            assert!(painted(&output, "Seed 42 · not standardized · no PCA"));
        }
        let ctx = egui::Context::default();
        crate::theme::configure(&ctx);
        let kind = apps::AppKind::ClassificationLearner;
        let mut desktop = Workspace::with_context(ctx.clone(), true);
        desktop.toolkits.open_tool(toolkits::Tool::App(kind));
        let mut app = ground_app(Preset::MediumTree);
        train(&mut app, &ws, false);
        let message = app.message.clone();
        assert!(message.contains("accuracy"));
        desktop.toolkits.apps.classification = app;
        let output = crate::headless::run(
            &ctx,
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1440., 900.),
                )),
                ..Default::default()
            },
            |ui| {
                desktop.toolkits.ui(ui.ctx(), false);
            },
        );
        let times = output
            .shapes
            .iter()
            .filter(|s| text_position(&s.shape, &message).is_some())
            .count();
        assert_eq!(times, 1);
    }

    /// Two groups beside a predictor near zero. At a size of 1e7 the margins have
    /// no correct digits left, and the solver stops before its tolerance.
    #[test]
    fn classification_learner_shows_the_warning_of_a_fit() {
        let ws = workspace(
            "rng(1);Y=[ones(60,1);2*ones(60,1)];X=[1e7*(Y+0.4*randn(120,1)) 1e-3*randn(120,1)];",
        );
        let p = palette();
        let warning = "Warning: fitcecoc: the solver stopped before it reached its tolerance";
        let mut app = app(Preset::LinearSvm);
        app.add(Preset::MediumTree);
        train(&mut app, &ws, true);
        assert!(app.models.iter().all(|m| m.result.is_some()));
        // The tree is selected: only the list marks the other model.
        let output = frame(&mut app, &ws);
        assert!(painted(&output, "Trained"));
        assert_eq!(text(&output, "Trained with a warning").1.len(), 1);
        assert!(!painted_start(&output, "Warning:"));
        app.selected = 0;
        let output = frame(&mut app, &ws);
        assert_eq!(text(&output, warning).0, p.warning);
        assert!(app.summary().unwrap().ends_with("dropped · with a warning"));
        // The status line tells it after the training, short and not in green.
        train(&mut app, &ws, false);
        let (message, status) = app.status();
        assert!(message.ends_with("dropped · with a warning"), "{message}");
        assert_eq!(status, toolkits::AppStatus::Plain);
        // What the warning advises helps.
        app.spec.standardize = true;
        train(&mut app, &ws, false);
        let output = frame(&mut app, &ws);
        assert!(!painted_start(&output, "Warning:"));
        assert!(!painted_start(&output, "Trained with a warning"));
        assert_eq!(app.status().1, toolkits::AppStatus::Success);
        assert!(app.models[0].result.as_ref().unwrap().accuracy > 80.);
    }

    fn painted_start(output: &egui::FullOutput, start: &str) -> bool {
        output.shapes.iter().any(
            |s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text().starts_with(start)),
        )
    }
    fn painted(output: &egui::FullOutput, label: &str) -> bool {
        output
            .shapes
            .iter()
            .any(|s| text_position(&s.shape, label).is_some())
    }
}
