# Keep the modes you need

Choose by hand what a small model remembers.

[Watch the video](https://matrust.dev/course/1813-reduce-methods/) (1:27)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Choose for yourself**

   The app can choose the states of a small model by itself. But the camera on the mast suffers from the shaking, so we decide what stays.

2. **Sort the model by its modes**

   A mode is one way in which the rover moves by itself. These commands sort the model, so that each state belongs to one mode.

3. **Read the list**

   The first mode is the current in the motor, the second is the drive. Then come the bouncing wheel, the shaking body and the sensor.

4. **Take three states out**

   Back to the Model Reducer. With Mode selection we untick what is too quick to matter. The current goes first, because it settles within a few thousandths of a second. Then go the two states of the bouncing wheel.

5. **The shaking is still there**

   Four states are left, and the curve still lies on the original.

6. **What if we drop the body too?**

   Without the shaking body, the curve gets smooth and wrong, as if the rover had no springs. That mode has to stay, so we tick both of its states again and export the model with them.

7. **Clean up a formula**

   A closed loop written as a fraction carries the same poles twice, above and below the line. That makes it look larger than it is. Pole-zero simplification cancels them, and six states become three.

8. **Save the small model**

   The model with the shaking goes into small-model.mat. Before you shrink a model, decide which motion you want to see.
