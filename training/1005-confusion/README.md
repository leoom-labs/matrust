# See which classes are mixed up

Read a confusion matrix and a ROC curve.

[Watch the video](https://matrust.dev/course/1005-confusion/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One number hides the mistakes**

   A tree names the ground under the rover from its shaking. It's right in 91 percent of all samples. But which grounds does it mix up?

2. **The confusion matrix counts every answer**

   The confusion matrix tells you. Each row is the true ground, and each column is what the tree said. So all the right answers stand on the diagonal, from corner to corner.

3. **Read the mistakes beside the diagonal**

   Concrete is almost clean, 99 out of 100. But 15 pieces of gravel were taken for grass, and 9 pieces of grass for gravel.

4. **Two questions, two numbers**

   Recall asks how much of the real gravel was found: 85 percent. Precision asks how often it's true when the tree says gravel: 90 percent.

5. **The ROC curve moves the limit**

   The tree also gives a score, and we decide from which score on we call it gravel. The ROC curve goes through all these limits. Up means more gravel is found, to the right means more false alarms.

6. **Close to the corner is good**

   Concrete goes straight into the corner. Gravel and grass turn away earlier. The area under a curve puts that into one number, and 1 is the best you can get.

7. **Decide which mistake costs more**

   If the rover has to slow down on gravel, missing it is the worse mistake. Then choose a point higher up on this curve and live with a few more false alarms.
