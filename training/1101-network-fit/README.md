# Train a small neural network

Let a network learn the battery voltage and stop in time.

[Watch the video](https://matrust.dev/course/1101-network-fit/) (1:32)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three values go in, one voltage comes out**

   The rover's battery voltage depends on the current, the used charge and the temperature. The battery test has 500 mixes of these three, each with its voltage. A small neural network can learn that.

2. **Give the app the battery test**

   In Neural Net Fitting, the three inputs are the predictors and the voltage is the response. Every sample is a row, so tell it that too.

3. **Keep some samples out of the training**

   15 percent of the samples are for validation and 15 for the test. The network never learns from those. The seed starts the random numbers, so with zero you'll get the same result as I do.

4. **Ten neurons, then train**

   Ten neurons are a fair start. A neuron adds up its inputs and bends the sum into a soft step, and the network mixes ten such steps into one voltage. Train.

5. **Stop when validation stops getting better**

   One pass through the training samples is an epoch. The error falls for a long time. Six times in a row validation got no better than at epoch 56, so the training stopped and went back to that point.

6. **Judge it by the test samples**

   The test samples are new to the network. Their mean squared error is 0.001. Take the root, and a typical miss is 0.03 volts on a battery of 24.

7. **Ask it, then save the weights**

   Export it and ask. At 3 amps, 5 amp hours used and 20 degrees, it says 23.96 volts. The weights are all it has learned, so save them together with the number of neurons.
