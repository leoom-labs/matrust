# Recognize classes with a network

Teach a network to name the ground and read its mistakes.

[Watch the video](https://matrust.dev/course/1103-network-classes/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three grounds, three signs**

   The rover should notice what it's driving on. We have 300 pieces of drives, and each one has three signs from the shaking sensor and the name of its ground: concrete, grass or gravel.

2. **Give the app signs and names**

   The signs are the predictors, the ground is the response, and every sample is a row. The names are class labels, so set this check mark.

3. **Train until validation stops getting better**

   Train. For classes the error is called cross-entropy. It gets large when the network is sure and wrong. Validation was best at epoch 15, and the app keeps the network from there.

4. **The matrix counts right and wrong names**

   This confusion matrix counts all answers. The classes stand in alphabetical order: concrete, grass, gravel. Watch the sides: here a column is the true ground.

5. **Read the mistakes**

   On the diagonal the name is right, and that's 289 of 300. Grass and gravel are mixed up five times in each direction. All the concrete was found.

6. **ROC: hits against false alarms**

   A ROC curve shows found samples against false alarms. All three curves go close to this corner, and concrete gets there first.

7. **Keep the weights**

   Export it and save the weights and the number of neurons. If the rover should tell grass from gravel better, it needs another sign, because more training won't separate samples that shake alike.
