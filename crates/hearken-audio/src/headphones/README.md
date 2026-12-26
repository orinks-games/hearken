# Horizontal headphone responses

The measurements come from Bill Gardner and Keith Martin, [HRTF Measurements of a KEMAR Dummy-Head Microphone](https://sound.media.mit.edu/resources/KEMAR.html), MIT Media Lab, May 1994. The data is copyright 1994 MIT Media Laboratory. The [source terms](https://sound.media.mit.edu/resources/KEMAR/README) permit use with author attribution. Please keep the attribution in products that use these filters.

The table covers elevation zero in five-degree steps from straight ahead to directly behind. It uses both ears for each direction on the right. For a source on the left the renderer exchanges ears.

To rebuild the table, download [compact.zip](https://sound.media.mit.edu/resources/KEMAR/compact.zip) and run `python tools/kemar.py path/to/compact.zip` in the hearken-audio crate with NumPy installed. The script checks the input digest. It removes the average horizontal coloration and separates the arrival time difference from the frequency response.

Each of the 37 records in `kemar.bin` holds 97 signed little-endian 16-bit values. The first gives the difference in arrival time in tenths of a microsecond. The remaining values are 48 pairs of left and right filter taps in Q14 at 44,100 Hz.
