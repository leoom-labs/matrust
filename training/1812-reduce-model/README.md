# Make a model smaller

Seven numbers inside the model, and four are enough.

[Watch the video](https://matrust.dev/course/1812-reduce-model/) (1:17)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One model for the whole way**

   For the tests to come, we want one model from the voltage to the speed sensor. The script whole.m joins the drive, the springs and the sensor.

2. **Seven states**

   First run it, so that the model is in the Workspace. The result has seven states. A state is a number the model has to remember, such as a current or a position. More states mean slower tests.

3. **Which states matter?**

   The Model Reducer shows which of them matter. It gives each one a Hankel singular value. A tall bar stands for a state that does a lot between voltage and speed.

4. **Three can go**

   Click on the fourth bar, and the app keeps the first four. The number of states is called the order of a model. The last three do almost nothing, even though this scale makes them look taller than they are.

5. **Compare the two**

   Here is one volt on both models. The small one runs exactly on the large one, even in the shaking of the body on its springs.

6. **Try it with fewer**

   With only two states, the shaking is gone and the curve is wrong. So we go back to four, and that is the right size.

7. **Keep the small model**

   Export the small model to the Workspace, and save its four matrices in small-model.mat. Make a model as small as you can, but check it against the large one.
