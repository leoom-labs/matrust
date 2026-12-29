# Sort samples into classes

Train a tree that names the ground under the rover.

[Watch the video](https://matrust.dev/course/1004-classification/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Which ground is this?**

   On grass the rover needs more current than on concrete, so it should know what it's driving on. In this table every piece of a drive has a name for its ground, and three numbers from the shaking sensor.

2. **Open the Classification Learner**

   A name isn't a number. For names we need a classifier, a model that picks one class from a list. Press Ctrl+K and type "classification".

3. **Name the class and the predictors**

   The response is what we want to predict, the ground. As predictors we take only what the sensor gives us: how strong it shakes, how much of that is above 100 Hz, and the strongest tone.

4. **Add a tree and train it**

   A tree is a good first classifier. It asks one yes-or-no question after another, until only one ground is left. Add model puts it into the list, and Train selected does the rest.

5. **Read the accuracy**

   About 91 percent of the samples got the right name. That's an honest number, because with 5 folds every sample is judged by a tree that has never seen it.

6. **Look at the samples**

   The scatter plot has the strength of the shaking along the bottom and the share of high tones up the side. Concrete keeps to its own corner. Grass and gravel touch each other.

7. **Find the mistakes**

   A cross is a sample with the wrong name, and nearly all of them sit where grass meets gravel. That's the place to work on.
