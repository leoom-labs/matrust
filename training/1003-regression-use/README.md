# Use the model on new data

Export a trained model, test it on a new drive and save it.

[Watch the video](https://matrust.dev/course/1003-regression-use/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The model has only seen short pieces**

   This model predicts the rover's current from speed, slope and load. On short pieces of test drives it's about 0.22 A off. How does it do on a whole drive of two hours?

2. **Export the model**

   Export to workspace trains it once more, now on all 300 pieces, and calls it trainedModel.

3. **Leave out what it never saw**

   The long drive is loaded already, one reading every 10 seconds. The slowest training piece did 0.3 m/s, so the model knows nothing about standing still. We only keep the rows where the rover moves.

4. **Ask for a prediction**

   predictFcn wants the predictors in the order they had in the app: speed, slope, load. This drive carried no load, so the last column is zero. From the prediction we subtract the true current.

5. **Plot what's left**

   Now we plot it over time. A good model would leave a flat band around zero. Ours is 0.3 A too high for 50 minutes, then it's right, and later it's too low.

6. **Something is missing**

   The steps come from the ground. The drive starts on concrete, goes over gravel, then through grass, where the wheels roll harder, and ends on a hard yard. Nobody told the model, so it assumes something in between.

7. **Keep the recipe and the numbers**

   Generate script writes the whole training into a file, so you can repeat it with new data. The seven coefficients go into a MAT file. What the rover has to learn next is the ground it drives on.
