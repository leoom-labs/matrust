# Write your own block

A braking rule in a few lines of code, as a block in the model.

[Watch the video](https://matrust.dev/course/2109-own-block/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A plate four metres ahead**

   Our rover drives, but it doesn't know when to stop. Four metres ahead there's a steel plate it has to look at. The model already adds up the way, and subtracts it from those four metres. That's the way that's left.

2. **The rule for braking**

   The closer the plate, the slower the rover may drive. So the allowed speed is the root of two times the braking times the way that's left.

3. **What the file tells the model**

   The first part describes the block: one input, one output, fifty times a second. The second part runs at every step. It reads the input and writes the output.

4. **The library has no such block**

   But it has a block that runs a function of your own, a so-called S-function. In its dialog, I enter the name of my file, brake rule. The code stays in the file. Then I give the block a name that says what it does.

5. **Into the row**

   The way that's left goes in, and the allowed speed comes out. The next block passes on the smaller of two speeds: the one we want, or the one that's allowed.

6. **The drive to the plate**

   I run the model and open the scope. Above is the speed, and below it the way. After three seconds the rover begins to brake. It ends 20 centimetres before the plate, that's the safety distance in my file.

7. **When to write a block**

   Look in the library first, its blocks are tested. Write one of your own only when nothing there fits.
