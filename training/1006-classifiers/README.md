# Compare tree, neighbours and SVM

Train three classifiers on the same folds and keep the best.

[Watch the video](https://matrust.dev/course/1006-classifiers/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Can we beat the tree?**

   A tree names the ground under the rover from its shaking, and it's right in 91 percent of the samples. Let's see if another kind of model does better.

2. **Neighbours vote**

   Medium KNN learns nothing in advance. It looks up the ten known samples that are most alike and lets them vote. Add it to the list.

3. **An SVM draws a border**

   The other one is a support vector machine, SVM for short. It draws a straight border between two classes and keeps it as far away from both as it can.

4. **Put all predictors on one scale**

   Both of them measure distances. The strongest tone goes past 70, the share of high tones never gets past 1, so the tone would decide alone. Standardize predictors puts them all on the same scale.

5. **Train all and sort**

   Train all uses the same five folds for the three of them. Sorted by accuracy, the SVM leads with 96.33 percent, the neighbours have 95, and the tree comes last.

6. **Export the best one**

   Export takes the selected model, trained again on all samples. We give predictFcn a weak and a strong shake, and it says concrete and gravel.

7. **Save what it takes to build it again**

   A MAT file can't hold the model itself. It can hold the samples, their classes, and the centre and spread of the scale. With these four, one line builds the same SVM again.
