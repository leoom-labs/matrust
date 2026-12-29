# Run a ready model

See what a block diagram is before you build one.

[Watch the video](https://matrust.dev/course/2001-run-example/) (1:23)

## Files

This lesson needs no files.

## Steps

1. **Try it in a model first**

   The rover will get a new controller, and I want to try it in a model before anything moves. Such a model can be a block diagram. Let's see how a ready one works.

2. **Open the bouncing ball**

   Under Examples there are six small models. Bouncing Ball is a ball that falls from ten metres and jumps up again.

3. **Blocks and signals**

   Every box is a block, and it does one small calculation. The lines carry signals, which are values that change over time. The arrow shows where a signal goes.

4. **Follow the arrows**

   Gravity is a source, a block that needs no input. An integrator adds up what comes in, so gravity turns into velocity. A second one turns velocity into position.

5. **Run it**

   Run calculates eight seconds of the fall. It's done, but we don't see a ball. The line at the bottom says what's missing, a scope.

6. **Add a scope**

   A scope draws a signal over time. I drag one out of the library. Then I pull a line from the position to its input. The little triangles are called ports.

7. **Run again and look**

   Run once more, and double click the scope. There's the ball. It lands after about 1.4 seconds, and each jump is lower than the one before.

8. **Read any diagram this way**

   When a diagram is new to you, start at a source and follow one signal to the end. The model of our drive will need no more than four blocks.
