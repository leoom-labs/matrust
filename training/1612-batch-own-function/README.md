# Run your own function on a folder

Count the bolts on every photo and find the incomplete plates.

[Watch the video](https://matrust.dev/course/1612-batch-own-function/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Which plates miss a bolt?**

   That's the question this project started with. Our function find_bolts answers it for one photo. Now it gets the whole folder.

2. **Choose your own function**

   Pick Function by name, and type the name of ours, find_bolts. It returns an image and a struct, a small set of named values.

3. **Run it on every photo**

   Press Run all, the button above the list. Every photo goes through our function, and its line changes from pending to ok. The whole folder takes a few seconds. Twelve photos are ok, but one has an error.

4. **One bad file stops nothing**

   Photo thirteen is an empty file, because the power went while it was saved. The program reports that, and finishes all the others.

5. **Take the numbers along**

   Every good photo has a row with its bolts. Export the table to the Workspace.

6. **Ask for the incomplete plates**

   Which rows have fewer than twelve? Plates 3, 5, 8, 9 and 12. Let's look at number nine in the table first. That plate is another type with only four bolts, so it's complete.

7. **Save the answer**

   Four plates are incomplete, and the counts go into the project. Look at those four photos yourself before you order any bolts.
