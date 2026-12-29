# Find groups without labels

Sort shaking into groups when nobody has named them.

[Watch the video](https://matrust.dev/course/1104-clusters/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **No names this time**

   Suppose nobody wrote down the ground. We have 300 pieces of drives with three signs of shaking, and that's all. Do they fall into groups by themselves?

2. **Bring the signs to one scale**

   The strongest tone is a number in hertz, up to a hundred times larger than the others, so it would decide alone. Normalize gives all three signs the same weight.

3. **Set up a map of neurons**

   In Neural Net Clustering, take the signs, samples in rows, and a map of 8 by 8 neurons. Each neuron will stand for one kind of shaking, and neighbours on the map will be alike.

4. **See where the samples land**

   Train. The hits say how many samples each neuron has won, and two of them won nothing. Such empty places often lie between two groups.

5. **Dark links are borders**

   The distances show it better. A dark link means that two neighbours are very different. The links at this side are pale, so these neurons belong together. Then comes a dark band, and that's a border.

6. **Check it with the real names**

   Now for the test. Export the result and count the grounds in each column of the map. Concrete is on the left, grass in the middle, gravel on the right, and the map has never seen a name.
