# Limit and switch a signal

Give the model a real battery and make the rover stop at once.

[Watch the video](https://matrust.dev/course/2011-discontinuities/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **More volts than we have**

   At the start the error is one, so our controller asks for forty volts. The battery has 24, so the model promises too much.

2. **Limit the voltage**

   The Saturation block cuts off everything above and below two limits. I put it in front of the motor and call it Battery. The limits are 24 and minus 24.

3. **Drive with the limit**

   I let it drive for five seconds. With the limit it takes longer, and the speed goes a little too high. That's the version I save. What follows is an experiment.

4. **Ask for too much**

   Now I ask for 1.5 metres per second, which this motor can't reach, and at three seconds I ask it to stop.

5. **It doesn't stop**

   The rover drives on for more than a second. While the goal was out of reach, the integrator kept adding up. That's called windup.

6. **Watch the wish with a relay**

   To cut the voltage in time, I make room in front of the motor. A relay turns on above one limit and off below another. This one watches the wanted speed, and answers with one or zero.

7. **Pass on volts or zero**

   A switch has three inputs. It passes on the first one while the middle one is at least one half. So the motor gets the volts of the battery while the relay says one, and after that the zero of a Ground block.

8. **Now it stops**

   The rover slows down as soon as the wish is zero. Test with a goal out of reach. Against windup, the PID block has its own limit with clamping.
