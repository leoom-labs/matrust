# Use a model inside a model

Left and right wheel share one drive, and a change counts for both.

[Watch the video](https://matrust.dev/course/2107-model-reference/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A second wheel**

   Two wheels of the rover are driven, left and right, but our model has only one. I could copy all the blocks. Then I'd have to make every change twice.

2. **The drive becomes a part**

   The drive has a file of its own now, and a new name, wheel. The wanted speed now comes in through an input, and the measured speed goes out through an output.

3. **A model as a block**

   The new model is called rover. From the library I drag in the block called Model. In its dialog I enter the name of the file, wheel. That's a model reference, it reads the other file and doesn't copy it.

4. **Left and right**

   The two arrows at its sides are the input and the output of the wheel. I name it Left. Then I copy it, paste it, and call the copy Right.

5. **Both get the same wish**

   The step goes to both of them, and both speeds go to the scope. The list below shows the speed of each wheel, and the two curves lie on top of each other.

6. **Change it once**

   Now I open the wheel itself, and give the motor a load of twenty kilograms, as if it had to carry a heavy tool. Back in the rover, I run it again. Both sides need more time to get fast. The dashed line is the run before.

7. **One part, one file**

   A part that's used twice belongs in a file of its own. Then you repair it in one place, and nobody forgets the other side. Here, both sides use the same one.
