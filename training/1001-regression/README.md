# Predict a number from data

Train a first model and read how far off it is.

[Watch the video](https://matrust.dev/course/1001-regression/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **300 short pieces of test drives**

   How much current will the rover's next route need? This table holds 300 pieces of test drives, five seconds each. Speed, slope and load are known before a drive. The current is what we'd like to predict.

2. **Open the Regression Learner**

   Press Ctrl+K and type "regression". A regression model is one that predicts a number. Our table T can go in as it is.

3. **Say what to predict, and from what**

   The response is the number we want, so that's the current. The predictors are the things we know beforehand: speed, slope and load.

4. **Test on data the model hasn't seen**

   That's what K-fold validation is for. The app cuts the table into five parts, trains on four of them, tests on the fifth, and takes turns. Keep the seed, and you'll get the same cut again tomorrow.

5. **Start with a straight line**

   The model Linear is in the list from the start. Begin with this one, because every other model has to beat it. Then press Train selected.

6. **RMSE is the typical miss**

   RMSE is the typical size of a miss, in the same unit as the current. So on drives it hasn't seen, this model is about 0.32 A off.

7. **Compare prediction and truth**

   Each dot is one piece of a drive, the true current along the bottom and the prediction up the side. On the grey line the two agree. At high currents the dots hang below it, so on steep climbs this model promises too little.
