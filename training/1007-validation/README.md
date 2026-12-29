# Do not trust the training score

Tell a good model from one that learned its samples by heart.

[Watch the video](https://matrust.dev/course/1007-validation/) (1:13)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **100 percent is suspicious**

   Three models name the ground under the rover from its shaking. One of them gets all 300 samples right. That's a score I don't trust.

2. **Look at how it was tested**

   The reason is here. Resubstitution means that a model is tested on the same samples it was trained on.

3. **Why it can't be wrong**

   Fine KNN copies the answer of the one sample that is most alike. Ask it about a sample it already knows, and it finds that very sample. So the answer has to be right.

4. **Hold some samples back**

   So we switch to K-fold cross-validation. With 5 folds, every sample is judged by a model that has never seen it.

5. **Train again**

   Train all tests the three models again, and the 100 percent turn into 93.67. The tree falls too, from 97 to 91.

6. **The order has changed**

   Medium KNN asks ten neighbours instead of one. It came last on its own samples, and now it's the best of the three.

7. **That's called overfitting**

   A model that learns its samples by heart, noise and all, is overfitted. You can tell by the gap between the two scores. So look at the training score if you like, but choose by the folds.
