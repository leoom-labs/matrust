# Get a model from measurements

Turn a test drive into a formula for the rover's speed.

[Watch the video](https://matrust.dev/course/1801-identify/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A test drive with jumps**

   The rover should hold its speed by itself, so we need to know how it answers to a voltage. It drove for 30 seconds, and the voltage jumped up and down.

2. **Voltage in, speed out**

   System Identification builds a model from such data. The speed is the output, the thing that follows when the voltage changes. The voltage is the input, the thing we set. Once both are chosen, the app draws them.

3. **How often it was measured**

   One more number is needed, the sample time between two readings. Here one reading came every 0.02 seconds.

4. **Look at the drive first**

   The voltage jumps from one value to the next. The speed follows in a bend, because the rover has to pick up speed.

5. **Let the app find the formula**

   A model is a formula that behaves like the rover. This kind is called ARX. It works out the next speed from the last two speeds and the last two voltages.

6. **The fit says how good it is**

   The app has already found the four numbers in that formula. The fit is 98 percent, and at 100 the model would copy every reading.

7. **Compare it with the rover**

   Now let the model drive the same way. It gets nothing but the voltage, and its speed runs right along the measured one.

8. **Keep the model**

   The model is worth keeping. Export puts it into the Workspace, under the name arx1. We save its numbers in motor-model.mat, and from now on we can test ideas without driving.
