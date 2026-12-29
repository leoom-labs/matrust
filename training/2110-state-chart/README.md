# Describe behaviour with states

Drive and stop: a chart decides what the rover is doing.

[Watch the video](https://matrust.dev/course/2110-state-chart/) (1:34)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Who says that it's enough?**

   Our rover stands in front of the plate, but it still wants to drive. Only the braking rule holds it back. Who tells it that it has arrived?

2. **A chart in the model**

   That's a job for a state chart, and it takes the place of the step. A state is what the rover is doing right now, and it's always in exactly one.

3. **Drive and stop**

   The first state is called Drive. What stands behind entry happens once, at its start: the wish v becomes one metre per second. The second state is Stop, and when it begins, the wish goes back to zero.

4. **When it changes**

   The small arrow shows where the chart begins. An arrow from one state to another is called a transition. In square brackets stands its condition: less than 0.3 metres left.

5. **What goes in and out**

   The chart has to know the way that's left, so that's an input. The wish v is its output. Apply takes the chart over into the model.

6. **Connect and run**

   Back in the model, I call the chart Modes and draw the two lines. What's left goes in, the wish goes out. I run it and open the scope. Shortly after four seconds, Stop begins. Now the wish is zero, and the rover stands.

7. **States before arrows**

   I save it under a new name, modes. For your own chart, write down the states first, then the arrows.
