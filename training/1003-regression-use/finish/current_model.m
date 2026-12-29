% Regression Learner (MatRust app), generated 2026-12-28 10:23 UTC.
% Running this script reproduces the app's result.
% Linear interactions — 5-fold cross-validation
% Preprocessing uses training rows only. Holdout predictions are NaN outside the test set.
trainedModel = regressionLearnerRun(([T.('speed'), T.('slope'), T.('load')]), (T.('current')));
function [trained, predictions, result] = regressionLearnerRun(X, y)
if ~isnumeric(X) || ~isreal(X) || ~ismatrix(X) || ~isnumeric(y) || ~isreal(y) || ~isvector(y), error('Regression Learner: use a real predictor matrix and response vector'); end
X = double(X); y = double(y(:));
if size(X,1) ~= numel(y), error('Regression Learner: X has %d rows, y has %d', size(X,1), numel(y)); end
if size(X,1) > 20000, error('Regression Learner: X has %d rows (limit 20000)', size(X,1)); end
if size(X,2) < 1 || size(X,2) > 128, error('Regression Learner: X has %d predictors (expected 1 to 128)', size(X,2)); end
keep = ~isnan(y); result.dropped = sum(double(~keep)); result.records = find(keep); X = X(keep,:); y = y(keep);
if numel(y) < 3 || any(~isfinite(X(:))) || any(~isfinite(y)), error('Regression Learner: need at least three finite responses and finite predictors'); end
rng(1); partition = cvpartition(numel(y), 'KFold', 5);
predictions = NaN(size(y)); result.fold = zeros(size(y));
tic;
for fold = 1:partition.NumTestSets
trainRows = training(partition, fold); testRows = test(partition, fold);
[trainX, testX] = regressionLearnerPrepare(X(trainRows,:), X(testRows,:));
fitted = fitlm(trainX, y(trainRows), 'interactions');
predictions(testRows) = predict(fitted, testX); result.fold(testRows) = fold;
end
valid = ~isnan(predictions); actual = y(valid); predicted = predictions(valid); residual = actual - predicted;
if isempty(actual) || any(~isfinite(predicted)), error('Regression Learner: validation produced no finite predictions'); end
result.mse = mean(residual.^2); result.rmse = sqrt(result.mse); result.mae = mean(abs(residual));
total = sum((actual - mean(actual)).^2);
if total == 0, result.rsquared = NaN; else, result.rsquared = 1 - sum(residual.^2)/total; end
[allX, unused, mu, scale, center, coefficients] = regressionLearnerPrepare(X, X);
finalModel = fitlm(allX, y, 'interactions');
trained.RegressionModel = finalModel; trained.PredictorMean = mu; trained.PredictorScale = scale;
trained.PCACenter = center; trained.PCACoefficients = coefficients;
trained.predictFcn = @(newX) predict(finalModel, ((double(newX) - repmat(mu,size(newX,1),1))./repmat(scale,size(newX,1),1) - repmat(center,size(newX,1),1))*coefficients);
trained.NumObservations = numel(y); trained.Validation = '5-fold cross-validation';
result.seconds = toc; result.actual = actual; result.predicted = predicted; result.residual = residual;
result.X = X(valid,:); result.records = result.records(valid);
figure; subplot(1,2,1); plot(actual, predicted, 'o'); hold on; plot(actual, actual); hold off;
xlabel('Actual'); ylabel('Predicted'); title(sprintf('Validation RMSE %.5g', result.rmse));
subplot(1,2,2); plot(predicted, residual, 'o'); xlabel('Predicted'); ylabel('Residual');
end
function [A, B, mu, scale, center, coefficients] = regressionLearnerPrepare(A, B)
mu = zeros(1,size(A,2)); scale = ones(1,size(A,2));
center = zeros(1,size(A,2)); coefficients = eye(size(A,2));
end
