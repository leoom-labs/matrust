# Build your first model

Connect four blocks and see how fast the motor gets going.

[Watch the video](https://matrust.dev/course/2002-first-model/) (1:33)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Start with the motor you know**

   The new controller should drive a model before it drives the rover. Our motor is in the Workspace already, as a transfer function. That's a formula from input to output.

2. **Two numbers are enough**

   One volt gives 0.052 metres per second. And 0.197 seconds is the time constant, it says how slowly the motor reacts.

3. **Open an empty model**

   New model opens an empty canvas. I save it right away, under the name drive.

4. **Search for a block**

   The first block is a step, a source that jumps from one value to another. Type its name into the library and drag it out.

5. **Add three more blocks**

   A gain multiplies, and here it turns volts into speed. The transfer function lets that speed build up slowly, like a real motor. The scope goes at the end, it draws the curve.

6. **Connect outputs to inputs**

   Press on the output port, pull to the next input and let go. Three lines do it.

7. **Fill in the values**

   A double click opens the parameters, the settings of a block. The step goes to twelve volts. The gain gets its 0.0522, and the transfer function the time constant, followed by a one.

8. **Run it and check by hand**

   Three seconds of simulated time are enough. The scope shows the speed, and it levels off a little above 0.6. That fits, because twelve times 0.0522 is 0.63.
