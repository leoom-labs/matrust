# Compare several regression models

Train four models on the same data and pick one.

[Watch the video](https://matrust.dev/course/1002-regression-compare/) (1:32)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The misses follow a bend**

   A straight line predicts the rover's current, and it's about 0.32 A off. These residuals, the part it got wrong, are high at both ends and low in the middle. A straight line can't follow that.

2. **Add a tree**

   So let's add a competitor. A tree asks one yes-or-no question after another, about speed, slope and load, and has a number at the end of every branch. Add model puts it into the list.

3. **Add a Gaussian process**

   The second one is a Gaussian process, GP in the list. It lays a smooth surface through the data and bends wherever it needs to. It goes into the list too.

4. **Train them all on the same folds**

   Train all runs every model on the same five folds, so nobody gets the easier test. The smallest RMSE is on top. The Gaussian process is at 0.23, and the tree does worse than the line.

5. **Tell the model what you know**

   We know something that the app doesn't: power is force times speed. Linear interactions is the straight line plus all products, such as speed times slope. Add it and train it.

6. **The products win**

   It goes straight to the top with an RMSE of 0.219, and this time the residuals show no bend.

7. **Pick the model you can write down**

   The first two are nearly equal. But the Gaussian process needs all 300 samples for every prediction, and the winner needs seven coefficients. With a gap this small, I take the one I can write down.
